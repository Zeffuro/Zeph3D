#include "../dx12_upscaling.h"

#include <xess_d3d12.h>

#include <algorithm>
#include <bit>
#include <cmath>

#define EXPORT extern "C" __declspec(dllexport)

namespace {

using zeph_upscaling::ComPtr;
using zeph_upscaling::Frame;
using zeph_upscaling::Submissions;

struct Runtime {
    explicit Runtime(const wchar_t* path)
        : library(LoadLibraryExW(path, nullptr, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32))
    {
        if (!library) throw std::runtime_error("Load Intel XeSS runtime");
    }

    ~Runtime() { FreeLibrary(library); }
    Runtime(const Runtime&) = delete;
    Runtime& operator=(const Runtime&) = delete;

    template<typename Function>
    Function function(const char* name) const
    {
        const auto address = GetProcAddress(library, name);
        if (!address) throw std::runtime_error(name);
        return std::bit_cast<Function>(address);
    }

private:
    HMODULE library;
};

void check(xess_result_t value, const char* action)
{
    if (value != XESS_RESULT_SUCCESS) {
        std::fprintf(stderr, "%s: XeSS code %d\n", action, static_cast<int>(value));
        throw std::runtime_error(action);
    }
}

xess_quality_settings_t quality(uint32_t mode)
{
    switch (mode) {
    case 0: return XESS_QUALITY_SETTING_QUALITY;
    case 1: return XESS_QUALITY_SETTING_BALANCED;
    case 2: return XESS_QUALITY_SETTING_PERFORMANCE;
    default: throw std::runtime_error("Unknown XeSS quality mode");
    }
}

class Session {
    Runtime runtime;
    ComPtr<ID3D12Device> device;
    Submissions submissions;
    xess_context_handle_t context = nullptr;
    decltype(&xessDestroyContext) destroy;
    decltype(&xessD3D12Execute) execute;
    xess_quality_settings_t preset;
    uint32_t requested_scale;
    bool responsive_mask;

    void release_context()
    {
        if (context) {
            submissions.drain();
            check(destroy(context), "Destroy XeSS context");
            context = nullptr;
        }
    }

public:
    xess_2d_t input{};

    Session(const wchar_t* path, ID3D12Device* device, ID3D12CommandQueue* queue, uint32_t mode,
            uint32_t scale, bool responsive)
        : runtime(path), device(device), submissions(device, queue),
          destroy(runtime.function<decltype(destroy)>("xessDestroyContext")),
          execute(runtime.function<decltype(execute)>("xessD3D12Execute")), preset(quality(mode)),
          requested_scale(scale), responsive_mask(responsive)
    {
        if (scale && (scale < 25 || scale > 100)) throw std::runtime_error("Invalid XeSS render scale");
    }

    ~Session()
    {
        try {
            release_context();
        } catch (const std::exception& error) {
            std::fprintf(stderr, "Close XeSS: %s\n", error.what());
        }
    }

    int32_t resize(uint32_t width, uint32_t height)
    {
        release_context();
        const auto create = runtime.function<decltype(&xessD3D12CreateContext)>("xessD3D12CreateContext");
        const auto init = runtime.function<decltype(&xessD3D12Init)>("xessD3D12Init");
        const auto resolution = runtime.function<decltype(&xessGetOptimalInputResolution)>(
            "xessGetOptimalInputResolution");
        const auto velocity_scale = runtime.function<decltype(&xessSetVelocityScale)>("xessSetVelocityScale");
        check(create(device.Get(), &context), "Create XeSS context");
        xess_d3d12_init_params_t params{};
        params.outputResolution = {width, height};
        params.qualitySetting = preset;
        params.initFlags = XESS_INIT_FLAG_INVERTED_DEPTH;
        if (responsive_mask) params.initFlags |= XESS_INIT_FLAG_RESPONSIVE_PIXEL_MASK;
        check(init(context, &params), "Initialize HDR XeSS");
        xess_2d_t minimum{}, maximum{};
        check(resolution(context, &params.outputResolution, preset, &input, &minimum, &maximum),
              "Query XeSS input dimensions");
        if (requested_scale) {
            const auto lower = std::max(static_cast<double>(minimum.x) / width,
                                        static_cast<double>(minimum.y) / height);
            const auto upper = std::min(static_cast<double>(maximum.x) / width,
                                        static_cast<double>(maximum.y) / height);
            const auto requested = requested_scale / 100.0;
            if (lower > upper) {
                std::fprintf(stderr, "XeSS render scale %u%%: use recommended input %ux%u\n",
                             requested_scale, input.x, input.y);
            } else {
                const auto selected = std::clamp(requested, lower, upper);
                input = {static_cast<uint32_t>(std::round(width * selected)),
                         static_cast<uint32_t>(std::round(height * selected))};
                std::fprintf(stderr, "XeSS render scale %u%%: %ux%u (SDK range %ux%u to %ux%u)\n",
                             requested_scale, input.x, input.y, minimum.x, minimum.y,
                             maximum.x, maximum.y);
            }
        }
        if (!input.x || !input.y || input.x > width || input.y > height) {
            throw std::runtime_error("Invalid XeSS input dimensions");
        }
        // The history texture stores current minus previous, while XeSS expects the opposite.
        check(velocity_scale(context, -1.f, -1.f), "Set XeSS motion scale");
        const auto scale = std::max(static_cast<double>(width) / input.x, static_cast<double>(height) / input.y);
        return static_cast<int32_t>(std::ceil(8.0 * scale * scale));
    }

    void dispatch(ID3D12Resource* color, ID3D12Resource* depth, ID3D12Resource* motion,
                  ID3D12Resource* output, ID3D12Resource* response, const Frame& frame)
    {
        xess_d3d12_execute_params_t params{};
        params.pColorTexture = color;
        params.pVelocityTexture = motion;
        params.pDepthTexture = depth;
        params.pResponsivePixelMaskTexture = responsive_mask ? response : nullptr;
        params.pOutputTexture = output;
        params.jitterOffsetX = frame.jitter[0];
        params.jitterOffsetY = frame.jitter[1];
        params.exposureScale = 1.f;
        params.resetHistory = frame.reset;
        params.inputWidth = input.x;
        params.inputHeight = input.y;
        auto* list = submissions.begin();
        const auto result = execute(context, list, &params);
        if (result != XESS_RESULT_SUCCESS) list->Close();
        check(result, "Record XeSS dispatch");
        submissions.submit();
    }
};

Session* open(const wchar_t* loader, ID3D12Device* device, ID3D12CommandQueue* queue,
              uint32_t mode, uint32_t requested_scale, bool responsive)
{
    try {
        return new Session(loader, device, queue, mode, requested_scale, responsive);
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Open XeSS: %s\n", error.what());
        return nullptr;
    }
}

}

EXPORT uint32_t zeph_xess_abi() { return 2; }

EXPORT Session* zeph_xess_open(const wchar_t* loader, ID3D12Device* device,
                             ID3D12CommandQueue* queue, uint32_t mode, uint32_t requested_scale)
{
    return open(loader, device, queue, mode, requested_scale, false);
}

EXPORT Session* zeph_xess_open_responsive(const wchar_t* loader, ID3D12Device* device,
                                        ID3D12CommandQueue* queue, uint32_t mode, uint32_t requested_scale)
{
    return open(loader, device, queue, mode, requested_scale, true);
}

EXPORT bool zeph_xess_resize(Session* session, uint32_t width, uint32_t height, uint32_t* input_width,
                             uint32_t* input_height, int32_t* phases)
{
    try {
        *phases = session->resize(width, height);
        *input_width = session->input.x;
        *input_height = session->input.y;
        return true;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Resize XeSS: %s\n", error.what());
        return false;
    }
}

EXPORT bool zeph_xess_dispatch_responsive(Session* session, ID3D12Resource* color,
                                         ID3D12Resource* depth, ID3D12Resource* motion,
                                         ID3D12Resource* output, ID3D12Resource* response, const Frame* frame)
{
    try {
        session->dispatch(color, depth, motion, output, response, *frame);
        return true;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Evaluate XeSS: %s\n", error.what());
        return false;
    }
}

EXPORT bool zeph_xess_dispatch(Session* session, ID3D12Resource* color, ID3D12Resource* depth,
                              ID3D12Resource* motion, ID3D12Resource* output, const Frame* frame)
{
    return zeph_xess_dispatch_responsive(session, color, depth, motion, output, nullptr, frame);
}

EXPORT void zeph_xess_close(Session* session) { delete session; }
