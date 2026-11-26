#include <windows.h>
#include <d3d12.h>
#include <wrl/client.h>

#include <api/include/dx12/ffx_api_dx12.h>
#include <api/include/ffx_api_loader.h>
#include <upscalers/include/ffx_upscale.h>

#include <array>
#include <cstdio>
#include <memory>
#include <stdexcept>

#define EXPORT extern "C" __declspec(dllexport)
using Microsoft::WRL::ComPtr;

namespace {

void check(HRESULT value, const char* action)
{
    if (FAILED(value)) {
        std::fprintf(stderr, "%s: HRESULT 0x%08lx\n", action, static_cast<unsigned long>(value));
        throw std::runtime_error(action);
    }
}

void check_ffx(ffxReturnCode_t value, const char* action)
{
    if (value != FFX_API_RETURN_OK) {
        std::fprintf(stderr, "%s: FidelityFX code %u\n", action, value);
        throw std::runtime_error(action);
    }
}

struct Frame {
    float jitter[2];
    float near_plane;
    float vertical_fov;
    float elapsed_ms;
    uint32_t reset;
};

struct Submission {
    ComPtr<ID3D12CommandAllocator> allocator;
    ComPtr<ID3D12GraphicsCommandList> list;
    uint64_t completion = 0;
};

struct Session {
    HMODULE library = nullptr;
    HANDLE event = nullptr;
    ComPtr<ID3D12Device> device;
    ComPtr<ID3D12CommandQueue> queue;
    ComPtr<ID3D12Fence> fence;
    std::array<Submission, 3> submissions;
    uint64_t submitted = 0;
    ffxFunctions api{};
    ffxContext context = nullptr;
    FfxApiDimensions2D input{}, output{};
    int32_t phases = 0;

    ~Session()
    {
        if (context) {
            try {
                wait(submitted);
                check_ffx(api.DestroyContext(&context, nullptr), "Destroy FSR context");
            } catch (const std::exception& error) {
                std::fprintf(stderr, "Close FSR: %s\n", error.what());
            }
        }
        if (event) {
            CloseHandle(event);
        }
        if (library) {
            FreeLibrary(library);
        }
    }

    void wait(uint64_t value)
    {
        const auto completed = fence->GetCompletedValue();
        if (completed == UINT64_MAX) {
            throw std::runtime_error("FidelityFX device removed");
        }
        if (completed < value) {
            check(fence->SetEventOnCompletion(value, event), "Schedule FSR completion");
            if (WaitForSingleObject(event, 8000) != WAIT_OBJECT_0) {
                throw std::runtime_error("FidelityFX fence timed out");
            }
        }
    }

    void resize(uint32_t width, uint32_t height)
    {
        if (context) {
            wait(submitted);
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
        auto& work = submissions[submitted % submissions.size()];
        wait(work.completion);
        if (work.list) {
            check(work.allocator->Reset(), "Reset FSR allocator");
            check(work.list->Reset(work.allocator.Get(), nullptr), "Reset FSR list");
        } else {
            check(device->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT, IID_PPV_ARGS(&work.allocator)),
                  "Create FSR allocator");
            check(device->CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, work.allocator.Get(), nullptr,
                                            IID_PPV_ARGS(&work.list)), "Create FSR list");
        }
        constexpr auto srv = FFX_API_RESOURCE_STATE_PIXEL_COMPUTE_READ;
        ffxDispatchDescUpscale desc{};
        desc.header.type = FFX_API_DISPATCH_DESC_TYPE_UPSCALE;
        desc.commandList = work.list.Get();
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
        check_ffx(api.Dispatch(&context, &desc.header), "Dispatch FSR");
        check(work.list->Close(), "Close FSR list");
        ID3D12CommandList* commands[] = {work.list.Get()};
        queue->ExecuteCommandLists(1, commands);
        check(queue->Signal(fence.Get(), submitted + 1), "Signal FSR completion");
        work.completion = ++submitted;
    }
};

}

EXPORT uint32_t zeph_fsr_abi() { return 1; }

EXPORT Session* zeph_fsr_open(const wchar_t* loader, ID3D12Device* device, ID3D12CommandQueue* queue)
{
    try {
        auto session = std::make_unique<Session>();
        session->library = LoadLibraryExW(loader, nullptr,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (!session->library) {
            throw std::runtime_error("Load AMD FidelityFX loader");
        }
        ffxLoadFunctions(&session->api, session->library);
        if (!session->api.CreateContext || !session->api.DestroyContext || !session->api.Query || !session->api.Dispatch) {
            throw std::runtime_error("Incomplete FidelityFX loader");
        }
        session->device = device;
        session->queue = queue;
        check(device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&session->fence)), "Create FSR fence");
        session->event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
        if (!session->event) {
            throw std::runtime_error("Create FSR fence event");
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
