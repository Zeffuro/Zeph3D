#include "common.h"
#include "dlss_configuration.h"

#include <memory>
#include <string>
#include <utility>

#define EXPORT extern "C" __declspec(dllexport)

namespace {

using zeph_streamline::Camera;
using zeph_streamline::check;

struct Image {
    uint64_t image;
    uint64_t view;
    uint32_t width;
    uint32_t height;
    uint32_t format;
    uint32_t layout;
    uint32_t flags;
    uint32_t usage;
};

static_assert(sizeof(Image) == 40);

struct Session {
    zeph_streamline::SessionLease lease;
    HMODULE library = nullptr;
    FARPROC proc = nullptr;
    PFun_slShutdown* shutdown = nullptr;
    PFun_slFreeResources* free_resources = nullptr;
    PFun_slIsFeatureSupported* supported = nullptr;
    PFun_slGetFeatureFunction* get_feature_function = nullptr;
    PFun_slGetNewFrameToken* get_token = nullptr;
    PFun_slSetConstants* set_constants = nullptr;
    PFun_slSetTagForFrame* set_tags = nullptr;
    PFun_slEvaluateFeature* evaluate = nullptr;
    std::filesystem::path directory;
    std::string project_id;
    std::string engine_version;
    sl::ViewportHandle viewport{0};
    zeph_streamline::DlssConfiguration configuration;
    zeph_streamline::DlssInput input{};
    uint32_t output_width = 0;
    uint32_t output_height = 0;
    uint32_t next_frame = 1;
    bool resources_live = false;
    bool reset_history = true;

    template<typename Function>
    Function* function(const char* name)
    {
        return zeph_streamline::function<Function>(library, name);
    }

    void stop() noexcept
    {
        const auto quit = std::exchange(shutdown, nullptr);
        if (quit) {
            if (std::exchange(resources_live, false)) {
                const auto result = free_resources(sl::kFeatureDLSS, viewport);
                if (result != sl::Result::eOk) {
                    std::fprintf(stderr, "Release Vulkan DLSS resources: %s\n", sl::getResultAsStr(result));
                }
            }
            const auto result = quit();
            if (result != sl::Result::eOk) {
                std::fprintf(stderr, "Shut down Vulkan Streamline: %s\n", sl::getResultAsStr(result));
            }
        }
    }

    ~Session()
    {
        stop();
        if (library) {
            FreeLibrary(library);
        }
    }

    void start(const wchar_t* sdk_dir, const char* title, const char* version, uint32_t application_id)
    {
        directory = std::filesystem::absolute(sdk_dir);
        if (title) {
            project_id = title;
        }
        engine_version = version;
        library = zeph_streamline::load_interposer(directory);
        proc = GetProcAddress(library, "vkGetInstanceProcAddr");
        if (!proc) {
            throw std::runtime_error("Streamline Vulkan entry point is missing");
        }
        const auto init = function<PFun_slInit>("slInit");
        const auto quit = function<PFun_slShutdown>("slShutdown");
        free_resources = function<PFun_slFreeResources>("slFreeResources");
        supported = function<PFun_slIsFeatureSupported>("slIsFeatureSupported");
        get_feature_function = function<PFun_slGetFeatureFunction>("slGetFeatureFunction");
        get_token = function<PFun_slGetNewFrameToken>("slGetNewFrameToken");
        set_constants = function<PFun_slSetConstants>("slSetConstants");
        set_tags = function<PFun_slSetTagForFrame>("slSetTagForFrame");
        evaluate = function<PFun_slEvaluateFeature>("slEvaluateFeature");

        const wchar_t* paths[] = {directory.c_str()};
        constexpr sl::Feature feature = sl::kFeatureDLSS;
        sl::Preferences preferences;
        preferences.renderAPI = sl::RenderAPI::eVulkan;
        preferences.flags = sl::PreferenceFlags::eDisableCLStateTracking |
                            sl::PreferenceFlags::eUseFrameBasedResourceTagging;
        preferences.engine = sl::EngineType::eCustom;
        preferences.engineVersion = engine_version.c_str();
        preferences.projectId = project_id.empty() ? nullptr : project_id.c_str();
        preferences.applicationId = application_id;
        preferences.pathsToPlugins = paths;
        preferences.numPathsToPlugins = _countof(paths);
        preferences.featuresToLoad = &feature;
        preferences.numFeaturesToLoad = 1;
        preferences.logMessageCallback = zeph_streamline::log_message;
        check(init(preferences, sl::kSDKVersion));
        shutdown = quit;

        sl::FeatureRequirements requirements;
        check(function<PFun_slGetFeatureRequirements>("slGetFeatureRequirements")(feature, requirements));
        // Resize and shutdown drain the renderer's single wgpu queue.
        if (requirements.vkNumGraphicsQueuesRequired || requirements.vkNumComputeQueuesRequired ||
            requirements.vkNumOpticalFlowQueuesRequired) {
            throw std::runtime_error("Vulkan DLSS requires additional queues");
        }
    }

    void resize(uint32_t width, uint32_t height)
    {
        const auto options = configuration.options(width, height);
        const auto optimal = zeph_streamline::sr_function<PFun_slDLSSGetOptimalSettings>(
            get_feature_function, "slDLSSGetOptimalSettings");
        const auto set_options = zeph_streamline::sr_function<PFun_slDLSSSetOptions>(
            get_feature_function, "slDLSSSetOptions");
        const auto next_input = configuration.input(options, optimal);
        if (resources_live) {
            check(free_resources(sl::kFeatureDLSS, viewport));
            resources_live = false;
            reset_history = true;
        }
        check(set_options(viewport, options));
        input = next_input;
        output_width = width;
        output_height = height;
        reset_history = true;
    }

    void record(void* command, const Image* images, const Camera& camera)
    {
        constexpr sl::BufferType types[] = {
            sl::kBufferTypeScalingInputColor, sl::kBufferTypeDepth, sl::kBufferTypeMotionVectors,
            sl::kBufferTypeScalingOutputColor, sl::kBufferTypeExposure,
        };
        sl::Resource resources[_countof(types)];
        sl::Extent extents[_countof(types)];
        sl::ResourceTag tags[_countof(types)];
        const auto width = input.width;
        const auto height = input.height;
        const uint32_t widths[] = {width, width, width, output_width, 1};
        const uint32_t heights[] = {height, height, height, output_height, 1};
        for (size_t i = 0; i < _countof(types); ++i) {
            const auto& image = images[i];
            if (!image.image || !image.view || image.width != widths[i] || image.height != heights[i]) {
                throw std::runtime_error("Invalid Vulkan DLSS image or extent");
            }
            auto& resource = resources[i];
            resource.type = sl::ResourceType::eTex2d;
            resource.native = reinterpret_cast<void*>(image.image);
            resource.view = reinterpret_cast<void*>(image.view);
            resource.width = image.width;
            resource.height = image.height;
            resource.nativeFormat = image.format;
            resource.state = image.layout;
            resource.flags = image.flags;
            resource.usage = image.usage;
            resource.mipLevels = resource.arrayLayers = 1;
            extents[i] = {0, 0, image.width, image.height};
            tags[i] = {&resource, types[i], sl::ResourceLifecycle::eOnlyValidNow, &extents[i]};
        }

        sl::FrameToken* token = nullptr;
        const auto frame = next_frame++;
        check(get_token(token, &frame));
        auto constants = zeph_streamline::constants(camera, width, height, output_width, output_height);
        if (reset_history) {
            constants.reset = sl::Boolean::eTrue;
        }
        check(set_constants(constants, *token, viewport));
        check(set_tags(*token, viewport, tags, _countof(tags), command));
        const sl::BaseStructure* inputs[] = {&viewport};
        resources_live = true;
        check(evaluate(sl::kFeatureDLSS, *token, inputs, _countof(inputs), command));
        reset_history = false;
    }
};

}

EXPORT Session* zeph_dlss_vk_open(const wchar_t* sdk_dir, const char* project_id,
                                  const char* engine_version, uint32_t application_id)
{
    if (!sdk_dir || !engine_version) {
        return nullptr;
    }
    try {
        auto session = std::make_unique<Session>();
        session->start(sdk_dir, project_id, engine_version, application_id);
        return session.release();
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Initialize Vulkan Streamline: %s\n", error.what());
        return nullptr;
    }
}

EXPORT FARPROC zeph_dlss_vk_proc(const Session* session)
{
    return session->proc;
}

EXPORT bool zeph_dlss_vk_supported(const Session* session, void* physical_device)
{
    if (!session->shutdown || !physical_device) {
        return false;
    }
    try {
        sl::AdapterInfo adapter;
        adapter.vkPhysicalDevice = physical_device;
        check(session->supported(sl::kFeatureDLSS, adapter));
        return true;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Query Vulkan DLSS support: %s\n", error.what());
        return false;
    }
}

EXPORT bool zeph_dlss_vk_configure_v1(Session* session, uint32_t mode, uint32_t model, uint32_t percent)
{
    return session && session->shutdown && !session->output_width &&
        zeph_streamline::configure_dlss(session->configuration, mode, model, percent);
}

EXPORT bool zeph_dlss_vk_resize(Session* session, uint32_t width, uint32_t height,
                               uint32_t* input_width, uint32_t* input_height)
{
    if (!session->shutdown || !width || !height || !input_width || !input_height) {
        return false;
    }
    try {
        session->resize(width, height);
        *input_width = session->input.width;
        *input_height = session->input.height;
        return true;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Size Vulkan DLSS: %s\n", error.what());
        return false;
    }
}

EXPORT bool zeph_dlss_vk_evaluate(Session* session, void* command, const Image* images, const Camera* camera)
{
    if (!session->shutdown || !session->output_width || !command || !images || !camera) {
        return false;
    }
    try {
        session->record(command, images, *camera);
        return true;
    } catch (const std::exception& error) {
        session->reset_history = true;
        std::fprintf(stderr, "Evaluate Vulkan DLSS: %s\n", error.what());
        return false;
    }
}

EXPORT void zeph_dlss_vk_shutdown(Session* session)
{
    // The caller drains GPU work before shutdown and retains the session until VkInstance teardown.
    session->stop();
}

EXPORT void zeph_dlss_vk_close(Session* session)
{
    delete session;
}
