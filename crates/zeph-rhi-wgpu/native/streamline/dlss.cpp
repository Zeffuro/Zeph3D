#include "frame_generation.h"
#include "present.h"
#include "reflex.h"

#include <sl_dlss.h>
#include <sl_helpers.h>
#include <sl_security.h>

#include <cstdio>
#include <deque>
#include <filesystem>
#include <memory>
#include <stdexcept>

#define EXPORT extern "C" __declspec(dllexport)
using Microsoft::WRL::ComPtr;

namespace {

void check(sl::Result result)
{
    if (result != sl::Result::eOk) {
        throw std::runtime_error(sl::getResultAsStr(result));
    }
}

void check(HRESULT result)
{
    if (FAILED(result)) {
        char message[32]{};
        std::snprintf(message, sizeof(message), "HRESULT 0x%08lx", static_cast<unsigned long>(result));
        throw std::runtime_error(message);
    }
}

void log_message(sl::LogType type, const char* message)
{
    if (type != sl::LogType::eInfo) {
        std::fprintf(stderr, "%s", message);
    }
}

struct Camera {
    float projection[4][4];
    float inverse_projection[4][4];
    float previous_from_current[4][4];
    float current_from_previous[4][4];
    float position[4];
    float forward[4];
    float up[4];
    float right[4];
    float jitter[2];
    float near_plane;
    float fov;
    uint32_t reset;
};

struct Submission {
    ComPtr<ID3D12CommandAllocator> allocator;
    ComPtr<ID3D12GraphicsCommandList> list;
    uint64_t completion = 0;
};

struct Session {
    HMODULE library = nullptr;
    PFun_slShutdown* shutdown = nullptr;
    ComPtr<ID3D12Device> device;
    ComPtr<ID3D12CommandQueue> queue;
    ComPtr<ID3D12Fence> fence;
    std::unique_ptr<Swapchain> swapchain;
    Reflex reflex;
    std::unique_ptr<FrameGeneration> frame_generation;
    bool dlss = false;
    bool request_generation = false;
    bool generation_inputs = false;
    const sl::FrameToken* frame_token = nullptr;
    uint32_t next_frame = 1;
    bool rendering = false;
    PFun_slGetNewFrameToken* get_token = nullptr;
    PFun_slSetConstants* set_constants = nullptr;
    PFun_slSetTagForFrame* set_tags = nullptr;
    PFun_slEvaluateFeature* evaluate = nullptr;
    sl::DLSSOptions options;
    sl::DLSSOptimalSettings dimensions;
    sl::ViewportHandle viewport{0};
    std::deque<Submission> pending;
    uint64_t submitted = 0;

    template<typename Func>
    Func* function(const char* name)
    {
        const auto address = GetProcAddress(library, name);
        if (!address) {
            throw std::runtime_error(name);
        }
        return reinterpret_cast<Func*>(address);
    }

    template<typename Func>
    Func* sr_function(const char* name)
    {
        void* address = nullptr;
        check(function<PFun_slGetFeatureFunction>("slGetFeatureFunction")(sl::kFeatureDLSS, name, address));
        if (!address) {
            throw std::runtime_error(name);
        }
        return reinterpret_cast<Func*>(address);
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

    void size(uint32_t width, uint32_t height, bool resizing)
    {
        options.outputWidth = width;
        options.outputHeight = height;
        check(sr_function<PFun_slDLSSGetOptimalSettings>("slDLSSGetOptimalSettings")(options, dimensions));
        if (!dimensions.optimalRenderWidth || !dimensions.optimalRenderHeight) {
            throw std::runtime_error("DLSS requires a larger output");
        }
        if (resizing) {
            check(function<PFun_slFreeResources>("slFreeResources")(sl::kFeatureDLSS, viewport));
        }
        check(sr_function<PFun_slDLSSSetOptions>("slDLSSSetOptions")(viewport, options));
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

void matrix(sl::float4x4& target, const float (&source)[4][4])
{
    for (uint32_t row = 0; row < 4; ++row) {
        target[row] = {source[row][0], source[row][1], source[row][2], source[row][3]};
    }
}

sl::Constants constants(const Session& session, const Camera& camera)
{
    sl::Constants c;
    matrix(c.cameraViewToClip, camera.projection);
    matrix(c.clipToCameraView, camera.inverse_projection);
    matrix(c.clipToPrevClip, camera.previous_from_current);
    matrix(c.prevClipToClip, camera.current_from_previous);
    c.cameraPos = {camera.position[0], camera.position[1], camera.position[2]};
    c.cameraFwd = {camera.forward[0], camera.forward[1], camera.forward[2]};
    c.cameraUp = {camera.up[0], camera.up[1], camera.up[2]};
    c.cameraRight = {camera.right[0], camera.right[1], camera.right[2]};
    c.cameraNear = camera.near_plane;
    c.cameraFar = 100000.0f;
    c.cameraFOV = camera.fov;
    c.cameraAspectRatio = static_cast<float>(session.options.outputWidth) / session.options.outputHeight;
    c.cameraPinholeOffset = {0, 0};
    c.jitterOffset = {camera.jitter[0], camera.jitter[1]};
    c.mvecScale = {1.0f / session.dimensions.optimalRenderWidth,
                   1.0f / session.dimensions.optimalRenderHeight};
    c.depthInverted = c.cameraMotionIncluded = sl::Boolean::eTrue;
    c.motionVectors3D = c.orthographicProjection = sl::Boolean::eFalse;
    c.reset = camera.reset ? sl::Boolean::eTrue : sl::Boolean::eFalse;
    return c;
}

}

EXPORT uint32_t zeph_streamline_abi()
{
    return 2;
}

static Session* open_streamline(const wchar_t* sdk_dir, const char* engine_version, bool dlss, bool generation)
{
    try {
        auto session = std::make_unique<Session>();
        const auto path = std::filesystem::absolute(sdk_dir);
        const auto interposer = path / L"sl.interposer.dll";
        if (!sl::security::verifyEmbeddedSignature(interposer.c_str())) {
            throw std::runtime_error("NVIDIA signature verification failed");
        }
        session->library = LoadLibraryExW(interposer.c_str(), nullptr,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (!session->library) {
            throw std::runtime_error("Could not load the Streamline interposer");
        }
        const auto init = session->function<PFun_slInit>("slInit");
        const auto shutdown = session->function<PFun_slShutdown>("slShutdown");
        const wchar_t* paths[] = {path.c_str()};
        const sl::Feature features[] = {sl::kFeatureReflex, sl::kFeatureDLSS, sl::kFeatureDLSS_G};
        sl::Preferences preferences;
        preferences.flags = sl::PreferenceFlags::eDisableCLStateTracking |
                            sl::PreferenceFlags::eUseManualHooking |
                            sl::PreferenceFlags::eUseFrameBasedResourceTagging;
        preferences.engineVersion = engine_version;
        preferences.projectId = "9db18d60-3107-487d-bd29-1d257907ac31";
        preferences.pathsToPlugins = paths;
        preferences.numPathsToPlugins = 1;
        preferences.featuresToLoad = features;
        preferences.numFeaturesToLoad = generation ? _countof(features) : dlss ? 2 : 1;
        preferences.logMessageCallback = log_message;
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

EXPORT Session* zeph_dlss_open(const wchar_t* sdk_dir, const char* engine_version, bool dlss)
{
    return open_streamline(sdk_dir, engine_version, dlss, false);
}

EXPORT Session* zeph_frame_generation_open(const wchar_t* sdk_dir, const char* engine_version, bool dlss)
{
    if (!dlss) {
        return nullptr;
    }
    return open_streamline(sdk_dir, engine_version, dlss, true);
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
                throw std::runtime_error("Frame Generation requires DLSS Quality and Reflex");
            }
            check(supported(sl::kFeatureDLSS_G, adapter));
        }
        session->get_token = session->function<PFun_slGetNewFrameToken>("slGetNewFrameToken");
        if (session->dlss) {
            session->set_constants = session->function<PFun_slSetConstants>("slSetConstants");
            session->set_tags = session->function<PFun_slSetTagForFrame>("slSetTagForFrame");
            session->evaluate = session->function<PFun_slEvaluateFeature>("slEvaluateFeature");
            check(device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&session->fence)));
            session->options.mode = sl::DLSSMode::eMaxQuality;
            session->options.colorBuffersHDR = sl::Boolean::eTrue;
            session->options.useAutoExposure = sl::Boolean::eFalse;
            session->size(width, height, false);
        }
        const auto format = bgra ? DXGI_FORMAT_B8G8R8A8_UNORM : DXGI_FORMAT_R8G8B8A8_UNORM;
        session->swapchain = std::make_unique<Swapchain>(device, queue, window,
            session->function<PFun_slUpgradeInterface>("slUpgradeInterface"), width, height, format,
            session->request_generation);
        if (session->request_generation) {
            session->frame_generation = std::make_unique<FrameGeneration>(
                session->function<PFun_slGetFeatureFunction>("slGetFeatureFunction"));
        }
        *input_width = session->dlss ? session->dimensions.optimalRenderWidth : 0;
        *input_height = session->dlss ? session->dimensions.optimalRenderHeight : 0;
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
            session->size(width, height, true);
        }
        session->swapchain->resize(width, height);
        *input_width = session->dlss ? session->dimensions.optimalRenderWidth : 0;
        *input_height = session->dlss ? session->dimensions.optimalRenderHeight : 0;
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
        const auto c = constants(*session, *camera);
        check(session->set_constants(c, token, session->viewport));

        constexpr auto srv_state = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE |
                                   D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        sl::Resource color_tag(sl::ResourceType::eTex2d, color, srv_state);
        sl::Resource depth_tag(sl::ResourceType::eTex2d, depth, srv_state);
        sl::Resource motion_tag(sl::ResourceType::eTex2d, motion, srv_state);
        sl::Resource exposure_tag(sl::ResourceType::eTex2d, exposure, srv_state);
        sl::Resource output_tag(sl::ResourceType::eTex2d, output, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        const sl::Extent input_extent{
            0, 0, session->dimensions.optimalRenderWidth, session->dimensions.optimalRenderHeight,
        };
        const sl::Extent output_extent{0, 0, session->options.outputWidth, session->options.outputHeight};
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
                session->options.outputWidth, session->options.outputHeight);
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
