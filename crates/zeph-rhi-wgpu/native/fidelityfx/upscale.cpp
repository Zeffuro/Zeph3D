#include "../dx12_upscaling.h"

#include <api/include/dx12/ffx_api_dx12.h>
#include <api/include/ffx_api_loader.h>
#include <upscalers/include/ffx_upscale.h>

#include <memory>

#define EXPORT extern "C" __declspec(dllexport)
using zeph_upscaling::ComPtr;
using zeph_upscaling::Frame;
using zeph_upscaling::Submissions;

namespace {

void check_ffx(ffxReturnCode_t value, const char* action)
{
    if (value != FFX_API_RETURN_OK) {
        std::fprintf(stderr, "%s: FidelityFX code %u\n", action, value);
        throw std::runtime_error(action);
    }
}

struct Session {
    HMODULE library = nullptr;
    ComPtr<ID3D12Device> device;
    Submissions submissions;
    ffxFunctions api{};
    ffxContext context = nullptr;
    FfxApiDimensions2D input{}, output{};
    int32_t phases = 0;

    Session(ID3D12Device* device, ID3D12CommandQueue* queue)
        : device(device), submissions(device, queue)
    {
    }

    ~Session()
    {
        if (context) {
            try {
                submissions.drain();
                check_ffx(api.DestroyContext(&context, nullptr), "Destroy FSR context");
            } catch (const std::exception& error) {
                std::fprintf(stderr, "Close FSR: %s\n", error.what());
            }
        }
        if (library) {
            FreeLibrary(library);
        }
    }

    void resize(uint32_t width, uint32_t height)
    {
        if (context) {
            submissions.drain();
            check_ffx(api.DestroyContext(&context, nullptr), "Release resized FSR context");
        }
        output = {width, height};
        ffxQueryDescUpscaleGetRenderResolutionFromQualityMode size{};
        size.header.type = FFX_API_QUERY_DESC_TYPE_UPSCALE_GETRENDERRESOLUTIONFROMQUALITYMODE;
        size.displayWidth = width;
        size.displayHeight = height;
        size.qualityMode = FFX_UPSCALE_QUALITY_MODE_QUALITY;
        size.pOutRenderWidth = &input.width;
        size.pOutRenderHeight = &input.height;
        check_ffx(api.Query(nullptr, &size.header), "Query FSR Quality extent");
        if (!input.width || !input.height) {
            throw std::runtime_error("FidelityFX requires a larger output");
        }
        ffxCreateBackendDX12Desc backend{};
        backend.header.type = FFX_API_CREATE_CONTEXT_DESC_TYPE_BACKEND_DX12;
        backend.device = device.Get();
        ffxCreateContextDescUpscale desc{};
        desc.header = {FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE, &backend.header};
        desc.flags = FFX_UPSCALE_ENABLE_HIGH_DYNAMIC_RANGE | FFX_UPSCALE_ENABLE_DEPTH_INVERTED |
                     FFX_UPSCALE_ENABLE_DEPTH_INFINITE | FFX_UPSCALE_ENABLE_AUTO_EXPOSURE;
        desc.maxRenderSize = input;
        desc.maxUpscaleSize = output;
        check_ffx(api.CreateContext(&context, &desc.header, nullptr), "Create FSR context");
        ffxQueryDescUpscaleGetJitterPhaseCount count{};
        count.header.type = FFX_API_QUERY_DESC_TYPE_UPSCALE_GETJITTERPHASECOUNT;
        count.renderWidth = input.width;
        count.displayWidth = width;
        count.pOutPhaseCount = &phases;
        check_ffx(api.Query(&context, &count.header), "Query FSR jitter phases");
        if (phases <= 0) {
            throw std::runtime_error("Invalid FSR jitter phase count");
        }
        ffxQueryGetProviderVersion version{};
        version.header.type = FFX_API_QUERY_DESC_TYPE_GET_PROVIDER_VERSION;
        check_ffx(api.Query(&context, &version.header), "Query FSR provider");
        std::fprintf(stderr, "FSR Quality provider %s: %ux%u -> %ux%u\n",
                     version.versionName ? version.versionName : "unknown",
                     input.width, input.height, output.width, output.height);
    }

    void dispatch(ID3D12Resource* color, ID3D12Resource* depth, ID3D12Resource* motion,
                  ID3D12Resource* result, const Frame& frame)
    {
        constexpr auto srv = FFX_API_RESOURCE_STATE_PIXEL_COMPUTE_READ;
        ffxDispatchDescUpscale desc{};
        desc.header.type = FFX_API_DISPATCH_DESC_TYPE_UPSCALE;
        auto* list = submissions.begin();
        desc.commandList = list;
        desc.color = ffxApiGetResourceDX12(color, srv);
        desc.depth = ffxApiGetResourceDX12(depth, srv);
        desc.motionVectors = ffxApiGetResourceDX12(motion, srv);
        desc.output = ffxApiGetResourceDX12(result, FFX_API_RESOURCE_STATE_UNORDERED_ACCESS);
        desc.jitterOffset = {frame.jitter[0], frame.jitter[1]};
        // Zeph stores current-minus-previous in its history texture.
        desc.motionVectorScale = {-1.f, -1.f};
        desc.renderSize = input;
        desc.upscaleSize = output;
        desc.frameTimeDelta = frame.elapsed_ms;
        desc.preExposure = 1.f;
        desc.reset = frame.reset != 0;
        desc.cameraNear = frame.near_plane;
        desc.cameraFar = 100000.f;
        desc.cameraFovAngleVertical = frame.vertical_fov;
        desc.viewSpaceToMetersFactor = 1.f;
        const auto result_code = api.Dispatch(&context, &desc.header);
        if (result_code != FFX_API_RETURN_OK) list->Close();
        check_ffx(result_code, "Dispatch FSR");
        submissions.submit();
    }
};

}

EXPORT uint32_t zeph_fsr_abi() { return 1; }

EXPORT Session* zeph_fsr_open(const wchar_t* loader, ID3D12Device* device, ID3D12CommandQueue* queue)
{
    try {
        auto session = std::make_unique<Session>(device, queue);
        session->library = LoadLibraryExW(loader, nullptr,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (!session->library) {
            throw std::runtime_error("Load AMD FidelityFX loader");
        }
        ffxLoadFunctions(&session->api, session->library);
        if (!session->api.CreateContext || !session->api.DestroyContext || !session->api.Query || !session->api.Dispatch) {
            throw std::runtime_error("Incomplete FidelityFX loader");
        }
        return session.release();
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Open FSR: %s\n", error.what());
        return nullptr;
    }
}

EXPORT bool zeph_fsr_resize(Session* session, uint32_t width, uint32_t height, uint32_t* input_width,
                           uint32_t* input_height, int32_t* phases)
{
    try {
        session->resize(width, height);
        *input_width = session->input.width;
        *input_height = session->input.height;
        *phases = session->phases;
        return true;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Resize FSR: %s\n", error.what());
        return false;
    }
}

EXPORT bool zeph_fsr_dispatch(Session* session, ID3D12Resource* color, ID3D12Resource* depth,
                             ID3D12Resource* motion, ID3D12Resource* output, const Frame* frame)
{
    try {
        session->dispatch(color, depth, motion, output, *frame);
        return true;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Evaluate FSR: %s\n", error.what());
        return false;
    }
}

EXPORT void zeph_fsr_close(Session* session) { delete session; }
