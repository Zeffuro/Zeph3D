#include "common.h"
#include "dlss_configuration.h"
#include "frame_generation.h"
#include "present.h"
#include "reflex.h"

#include <sl_security.h>

#include <deque>
#include <memory>
#include <string>

#define EXPORT extern "C" __declspec(dllexport)
using Microsoft::WRL::ComPtr;

HMODULE zeph_streamline::load_interposer(const std::filesystem::path& directory)
{
    const auto path = directory / L"sl.interposer.dll";
    if (!sl::security::verifyEmbeddedSignature(path.c_str())) {
        throw std::runtime_error("NVIDIA signature verification failed");
    }
    const auto library = LoadLibraryExW(path.c_str(), nullptr,
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!library) {
        throw std::runtime_error("Could not load the Streamline interposer");
    }
    return library;
}

namespace {

using zeph_streamline::Camera;
using zeph_streamline::check;

void check(HRESULT result)
{
    if (FAILED(result)) {
        char message[32]{};
        std::snprintf(message, sizeof(message), "HRESULT 0x%08lx", static_cast<unsigned long>(result));
        throw std::runtime_error(message);
    }
}

struct Submission {
    ComPtr<ID3D12CommandAllocator> allocator;
    ComPtr<ID3D12GraphicsCommandList> list;
    uint64_t completion = 0;
};

struct Session {
    zeph_streamline::SessionLease lease;
    HMODULE library = nullptr;
    PFun_slShutdown* shutdown = nullptr;
    std::string project_id;
    ComPtr<ID3D12Device> device;
    ComPtr<ID3D12CommandQueue> queue;
    ComPtr<ID3D12Fence> fence;
    std::unique_ptr<Swapchain> swapchain;
    Reflex reflex;
    std::unique_ptr<FrameGeneration> frame_generation;
    bool dlss = false;
    bool resources_live = false;
    bool request_generation = false;
    bool generation_inputs = false;
    const sl::FrameToken* frame_token = nullptr;
    uint32_t next_frame = 1;
    bool rendering = false;
    PFun_slGetNewFrameToken* get_token = nullptr;
    PFun_slSetConstants* set_constants = nullptr;
    PFun_slSetTagForFrame* set_tags = nullptr;
    PFun_slEvaluateFeature* evaluate = nullptr;
    zeph_streamline::DlssConfiguration configuration;
    zeph_streamline::DlssInput input{};
    uint32_t output_width = 0;
    uint32_t output_height = 0;
    sl::ViewportHandle viewport{0};
    std::deque<Submission> pending;
    uint64_t submitted = 0;

    template<typename Func>
    Func* function(const char* name)
    {
        return zeph_streamline::function<Func>(library, name);
    }

    template<typename Func>
    Func* sr_function(const char* name)
    {
        return zeph_streamline::sr_function<Func>(function<PFun_slGetFeatureFunction>("slGetFeatureFunction"), name);
    }

    ~Session()
    {
        if (frame_generation) {
            try {
                frame_generation->set_enabled(false);
            } catch (const std::exception& error) {
                std::fprintf(stderr, "Disable Frame Generation: %s\n", error.what());
            }
        }
        swapchain.reset();
        if (submitted && fence->GetCompletedValue() < submitted) {
            if (const auto event = CreateEventW(nullptr, FALSE, FALSE, nullptr)) {
                if (FAILED(fence->SetEventOnCompletion(submitted, event)) ||
                    WaitForSingleObject(event, 5000) != WAIT_OBJECT_0) {
                    std::fprintf(stderr, "Streamline evaluation fence did not finish\n");
                }
                CloseHandle(event);
            }
        }
        if (shutdown && shutdown() != sl::Result::eOk) {
            std::fprintf(stderr, "Streamline shutdown failed\n");
        }
        if (library) {
            FreeLibrary(library);
        }
    }

    void size(uint32_t width, uint32_t height)
    {
        const auto options = configuration.options(width, height);
        const auto next_input = configuration.input(options,
            sr_function<PFun_slDLSSGetOptimalSettings>("slDLSSGetOptimalSettings"));
        if (resources_live) {
            check(function<PFun_slFreeResources>("slFreeResources")(sl::kFeatureDLSS, viewport));
            resources_live = false;
        }
        check(sr_function<PFun_slDLSSSetOptions>("slDLSSSetOptions")(viewport, options));
        input = next_input;
        output_width = width;
        output_height = height;
    }

    Submission acquire_list()
    {
        const auto completed = fence->GetCompletedValue();
        if (completed == UINT64_MAX) {
            check(device->GetDeviceRemovedReason());
            throw std::runtime_error("Streamline submission fence is invalid");
        }
        Submission submission;
        while (!pending.empty() && pending.front().completion <= completed) {
            submission = std::move(pending.front());
            pending.pop_front();
        }
        if (submission.list) {
            check(submission.allocator->Reset());
            check(submission.list->Reset(submission.allocator.Get(), nullptr));
        } else {
            check(device->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT, IID_PPV_ARGS(&submission.allocator)));
            check(device->CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, submission.allocator.Get(),
                                            nullptr, IID_PPV_ARGS(&submission.list)));
        }
        return submission;
    }

    void begin_frame(bool ping, bool flash)
    {
        sl::FrameToken* token = nullptr;
        const auto index = next_frame++;
        check(get_token(token, &index));
        frame_token = token;
        rendering = false;
        generation_inputs = false;
        reflex.begin(*frame_token, ping, flash);
    }

    const sl::FrameToken& token()
    {
        if (!frame_token) {
            begin_frame(false, false);
        }
        return *frame_token;
    }

    void begin_render()
    {
        const auto& frame = token();
        if (!rendering) {
            reflex.mark(sl::PCLMarker::eSimulationEnd, frame);
            reflex.mark(sl::PCLMarker::eRenderSubmitStart, frame);
            rendering = true;
        }
    }
};

}

EXPORT uint32_t zeph_streamline_abi_v3()
{
    return 3;
}

static Session* open_streamline(const wchar_t* sdk_dir, const char* engine_version,
                                const char* project_id, uint32_t application_id, bool dlss, bool generation)
{
    try {
        auto session = std::make_unique<Session>();
        const auto path = std::filesystem::absolute(sdk_dir);
        session->library = zeph_streamline::load_interposer(path);
        const auto init = session->function<PFun_slInit>("slInit");
        const auto shutdown = session->function<PFun_slShutdown>("slShutdown");
        const wchar_t* paths[] = {path.c_str()};
        const sl::Feature features[] = {sl::kFeatureReflex, sl::kFeatureDLSS, sl::kFeatureDLSS_G};
        sl::Preferences preferences;
        preferences.flags = sl::PreferenceFlags::eDisableCLStateTracking |
                            sl::PreferenceFlags::eUseManualHooking |
                            sl::PreferenceFlags::eUseFrameBasedResourceTagging;
        preferences.engine = sl::EngineType::eCustom;
        preferences.engineVersion = engine_version;
        if (project_id) {
            session->project_id = project_id;
            preferences.projectId = session->project_id.c_str();
        }
        preferences.applicationId = application_id;
        preferences.pathsToPlugins = paths;
        preferences.numPathsToPlugins = 1;
        preferences.featuresToLoad = features;
        preferences.numFeaturesToLoad = generation ? _countof(features) : dlss ? 2 : 1;
        preferences.logMessageCallback = zeph_streamline::log_message;
        check(init(preferences, sl::kSDKVersion));
        session->shutdown = shutdown;
        session->dlss = dlss;
        session->request_generation = generation;
        return session.release();
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Initialize Streamline: %s\n", error.what());
        return nullptr;
    }
}

EXPORT Session* zeph_dlss_open(const wchar_t* sdk_dir, const char* engine_version,
                              const char* project_id, uint32_t application_id, bool dlss)
{
    return open_streamline(sdk_dir, engine_version, project_id, application_id, dlss, false);
}

EXPORT Session* zeph_frame_generation_open(const wchar_t* sdk_dir, const char* engine_version,
                                          const char* project_id, uint32_t application_id, bool dlss)
{
    if (!dlss) {
        return nullptr;
    }
    return open_streamline(sdk_dir, engine_version, project_id, application_id, dlss, true);
}

EXPORT bool zeph_dlss_configure_v1(Session* session, uint32_t mode, uint32_t model, uint32_t percent)
{
    return session && session->dlss && !session->device &&
        zeph_streamline::configure_dlss(session->configuration, mode, model, percent);
}

EXPORT bool zeph_dlss_attach(Session* session, ID3D12Device* device, ID3D12CommandQueue* queue, HWND window,
                            bool bgra, uint32_t width, uint32_t height, uint32_t reflex,
                            uint32_t* input_width, uint32_t* input_height)
{
    try {
        check(session->function<PFun_slSetD3DDevice>("slSetD3DDevice")(device));
        session->device = device;
        session->queue = queue;
        auto luid = device->GetAdapterLuid();
        sl::AdapterInfo adapter;
        adapter.deviceLUID = reinterpret_cast<uint8_t*>(&luid);
        adapter.deviceLUIDSizeInBytes = sizeof(luid);
        const auto supported = session->function<PFun_slIsFeatureSupported>("slIsFeatureSupported");
        session->reflex.configure(session->function<PFun_slGetFeatureFunction>("slGetFeatureFunction"),
            supported(sl::kFeaturePCL, adapter) == sl::Result::eOk,
            supported(sl::kFeatureReflex, adapter) == sl::Result::eOk, reflex);
        session->dlss = session->dlss && supported(sl::kFeatureDLSS, adapter) == sl::Result::eOk;
        if (!session->dlss && session->reflex.mode() == 0) {
            throw std::runtime_error("Requested Streamline features are unavailable for this adapter");
        }
        if (session->request_generation) {
            if (!session->dlss || session->reflex.mode() == 0) {
                throw std::runtime_error("Frame Generation requires DLSS and Reflex");
            }
            check(supported(sl::kFeatureDLSS_G, adapter));
        }
        session->get_token = session->function<PFun_slGetNewFrameToken>("slGetNewFrameToken");
        if (session->dlss) {
            session->set_constants = session->function<PFun_slSetConstants>("slSetConstants");
            session->set_tags = session->function<PFun_slSetTagForFrame>("slSetTagForFrame");
            session->evaluate = session->function<PFun_slEvaluateFeature>("slEvaluateFeature");
            check(device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&session->fence)));
            session->size(width, height);
        }
        const auto format = bgra ? DXGI_FORMAT_B8G8R8A8_UNORM : DXGI_FORMAT_R8G8B8A8_UNORM;
        session->swapchain = std::make_unique<Swapchain>(device, queue, window,
            session->function<PFun_slUpgradeInterface>("slUpgradeInterface"), width, height, format,
            session->request_generation);
        if (session->request_generation) {
            session->frame_generation = std::make_unique<FrameGeneration>(
                session->function<PFun_slGetFeatureFunction>("slGetFeatureFunction"));
        }
        *input_width = session->input.width;
        *input_height = session->input.height;
        return true;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Attach Streamline to Direct3D 12: %s\n", error.what());
        return false;
    }
}

EXPORT bool zeph_dlss_resize(Session* session, uint32_t width, uint32_t height,
                            uint32_t* input_width, uint32_t* input_height)
{
    try {
        if (session->frame_generation) {
            session->frame_generation->set_enabled(false);
        }
        if (session->dlss) {
            session->size(width, height);
        }
        session->swapchain->resize(width, height);
        *input_width = session->input.width;
        *input_height = session->input.height;
        return true;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Resize Streamline: %s\n", error.what());
        return false;
    }
}

EXPORT bool zeph_dlss_evaluate(Session* session, ID3D12Resource* color, ID3D12Resource* depth,
                              ID3D12Resource* motion, ID3D12Resource* output,
                              const Camera* camera, ID3D12Resource* exposure)
{
    try {
        auto submission = session->acquire_list();
        auto* list = submission.list.Get();
        const auto& token = session->token();
        const auto c = zeph_streamline::constants(*camera, session->input.width,
            session->input.height, session->output_width, session->output_height);
        check(session->set_constants(c, token, session->viewport));

        constexpr auto srv_state = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE |
                                   D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        sl::Resource color_tag(sl::ResourceType::eTex2d, color, srv_state);
        sl::Resource depth_tag(sl::ResourceType::eTex2d, depth, srv_state);
        sl::Resource motion_tag(sl::ResourceType::eTex2d, motion, srv_state);
        sl::Resource exposure_tag(sl::ResourceType::eTex2d, exposure, srv_state);
        sl::Resource output_tag(sl::ResourceType::eTex2d, output, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        const sl::Extent input_extent{0, 0, session->input.width, session->input.height};
        const sl::Extent output_extent{0, 0, session->output_width, session->output_height};
        const sl::Extent exposure_extent{0, 0, 1, 1};
        constexpr auto lifecycle = sl::ResourceLifecycle::eOnlyValidNow;
        const auto motion_lifetime = session->frame_generation ?
            sl::ResourceLifecycle::eValidUntilPresent : lifecycle;
        const sl::ResourceTag tags[] = {
            {&color_tag, sl::kBufferTypeScalingInputColor, lifecycle, &input_extent},
            {&depth_tag, sl::kBufferTypeDepth, motion_lifetime, &input_extent},
            {&motion_tag, sl::kBufferTypeMotionVectors, motion_lifetime, &input_extent},
            {&output_tag, sl::kBufferTypeScalingOutputColor, lifecycle, &output_extent},
            {&exposure_tag, sl::kBufferTypeExposure, lifecycle, &exposure_extent},
        };
        check(session->set_tags(token, session->viewport, tags, _countof(tags), list));
        const sl::BaseStructure* inputs[] = {&session->viewport};
        session->resources_live = true;
        check(session->evaluate(sl::kFeatureDLSS, token, inputs, _countof(inputs), list));
        check(list->Close());
        submission.completion = ++session->submitted;
        session->pending.push_back(std::move(submission));
        ID3D12CommandList* commands[] = {list};
        session->queue->ExecuteCommandLists(_countof(commands), commands);
        check(session->queue->Signal(session->fence.Get(), session->submitted));
        session->generation_inputs = true;
        return true;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Evaluate DLSS: %s\n", error.what());
        return false;
    }
}

EXPORT uint32_t zeph_reflex_mode(const Session* session)
{
    return session->reflex.mode();
}

EXPORT uint32_t zeph_reflex_message(const Session* session)
{
    return session->reflex.message();
}

EXPORT bool zeph_reflex_begin_frame(Session* session, bool ping, bool flash)
{
    try {
        session->begin_frame(ping, flash);
        return true;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Start Streamline frame: %s\n", error.what());
        return false;
    }
}

EXPORT bool zeph_reflex_begin_render(Session* session)
{
    try {
        session->begin_render();
        return true;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Start Streamline render: %s\n", error.what());
        return false;
    }
}

EXPORT bool zeph_reflex_report(const Session* session, uint32_t* frames, uint64_t* latest)
{
    try {
        session->reflex.report(*frames, *latest);
        return true;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Query Reflex report: %s\n", error.what());
        return false;
    }
}

static int32_t present_streamline(Session* session, ID3D12Resource* color, bool hudless)
{
    try {
        session->begin_render();
        auto* generation = session->frame_generation.get();
        if (generation) {
            generation->set_enabled(hudless && session->generation_inputs,
                session->output_width, session->output_height);
        }
        const bool presented = session->swapchain->present(color, session, [](void* context, bool begin) {
            auto& current = *static_cast<Session*>(context);
            const auto& frame = *current.frame_token;
            if (begin) {
                current.reflex.mark(sl::PCLMarker::eRenderSubmitEnd, frame);
                current.reflex.mark(sl::PCLMarker::ePresentStart, frame);
            } else {
                current.reflex.mark(sl::PCLMarker::ePresentEnd, frame);
                if (current.frame_generation) {
                    current.frame_generation->present(current.queue.Get());
                }
            }
        }, generation && generation->enabled() ? +[](void* context, ID3D12GraphicsCommandList* list,
                                                        ID3D12Resource* color) {
            auto& current = *static_cast<Session*>(context);
            current.frame_generation->tag(current.set_tags, current.token(), list, color);
        } : nullptr);
        session->frame_token = nullptr;
        return presented ? 1 : 0;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Present Streamline: %s\n", error.what());
        return -1;
    }
}

EXPORT int32_t zeph_dlss_present(Session* session, ID3D12Resource* color)
{
    return present_streamline(session, color, false);
}

EXPORT int32_t zeph_frame_generation_present(Session* session, ID3D12Resource* color, bool hudless)
{
    return present_streamline(session, color, hudless);
}

EXPORT uint64_t zeph_frame_generation_report(const Session* session)
{
    return session->frame_generation ? session->frame_generation->generated_frames() : 0;
}

EXPORT void zeph_dlss_close(Session* session)
{
    delete session;
}
