#include "present.h"

#include <cstdio>
#include <stdexcept>

using Microsoft::WRL::ComPtr;

namespace {

void check(HRESULT result, const char* action)
{
    if (FAILED(result)) {
        char message[128]{};
        std::snprintf(message, sizeof(message), "%s: HRESULT 0x%08lx",
                      action, static_cast<unsigned long>(result));
        throw std::runtime_error(message);
    }
}

D3D12_RESOURCE_BARRIER transition(ID3D12Resource* resource, D3D12_RESOURCE_STATES before,
                                   D3D12_RESOURCE_STATES after)
{
    D3D12_RESOURCE_BARRIER barrier{};
    barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    barrier.Transition = {resource, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, before, after};
    return barrier;
}

bool compatible(DXGI_FORMAT source, DXGI_FORMAT target)
{
    if (target == DXGI_FORMAT_B8G8R8A8_UNORM) {
        return source == target || source == DXGI_FORMAT_B8G8R8A8_UNORM_SRGB ||
               source == DXGI_FORMAT_B8G8R8A8_TYPELESS;
    }
    return source == target || source == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB ||
           source == DXGI_FORMAT_R8G8B8A8_TYPELESS;
}

}

Swapchain::Swapchain(ID3D12Device* device, ID3D12CommandQueue* command_queue, HWND window,
                       PFun_slUpgradeInterface* upgrade, uint32_t width, uint32_t height,
                       DXGI_FORMAT color_format, bool use_factory_proxy)
    : format(color_format), queue(command_queue)
{
    ComPtr<IDXGIFactory4> factory;
    check(CreateDXGIFactory2(0, IID_PPV_ARGS(&factory)), "Create DXGI factory");
    ComPtr<IDXGIFactory2> creator;
    if (use_factory_proxy) {
        void* proxy = factory.Get();
        if (upgrade(&proxy) != sl::Result::eOk || proxy == factory.Get()) {
            throw std::runtime_error("Missing Streamline factory proxy");
        }
        ComPtr<IDXGIFactory> wrapped;
        wrapped.Attach(static_cast<IDXGIFactory*>(proxy));
        check(wrapped.As(&creator), "Acquire Streamline factory interface");
    } else {
        creator = factory;
    }
    DXGI_SWAP_CHAIN_DESC1 descriptor{};
    descriptor.Width = width;
    descriptor.Height = height;
    descriptor.Format = format;
    descriptor.SampleDesc.Count = 1;
    descriptor.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    descriptor.BufferCount = 3;
    descriptor.Scaling = DXGI_SCALING_STRETCH;
    descriptor.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
    ComPtr<IDXGISwapChain1> base;
    check(creator->CreateSwapChainForHwnd(queue.Get(), window, &descriptor, nullptr, nullptr,
                                         &base), "Create Zeph window swapchain");
    if (!use_factory_proxy) {
        void* proxy = base.Get();
        if (upgrade(&proxy) != sl::Result::eOk || proxy == base.Get()) {
            throw std::runtime_error("Missing Streamline swapchain proxy");
        }
        base.Reset();
        base.Attach(static_cast<IDXGISwapChain1*>(proxy));
    }
    check(base.As(&chain), "Acquire DXGI swapchain buffers interface");
    check(factory->MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER), "Disable Alt+Enter");
    check(device->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT, IID_PPV_ARGS(&allocator)),
          "Create presentation allocator");
    check(device->CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, allocator.Get(), nullptr,
                                    IID_PPV_ARGS(&list)), "Create presentation command list");
    check(list->Close(), "Close initialized presentation command list");
    check(device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence)), "Create presentation fence");
    event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    if (!event) {
        throw std::runtime_error("Create presentation fence event");
    }
}

Swapchain::~Swapchain()
{
    try {
        wait_for_copy();
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Closing Streamline swapchain: %s\n", error.what());
    }
    CloseHandle(event);
}

void Swapchain::resize(uint32_t width, uint32_t height)
{
    wait_for_copy();
    check(chain->ResizeBuffers(0, width, height, format, 0), "Resize Streamline swapchain");
}

void Swapchain::wait_for_copy()
{
    if (copied && fence->GetCompletedValue() < copied) {
        check(fence->SetEventOnCompletion(copied, event), "Schedule presentation fence");
        if (WaitForSingleObject(event, 5000) != WAIT_OBJECT_0) {
            throw std::runtime_error("Presentation copy fence timed out");
        }
    }
}

bool Swapchain::present(ID3D12Resource* color, void* context, void (*mark)(void*, bool),
                        void (*tag)(void*, ID3D12GraphicsCommandList*, ID3D12Resource*))
{
    wait_for_copy();
    ComPtr<ID3D12Resource> target;
    check(chain->GetBuffer(chain->GetCurrentBackBufferIndex(), IID_PPV_ARGS(&target)), "Get DXGI backbuffer");
    const auto source_desc = color->GetDesc();
    const auto target_desc = target->GetDesc();
    if (source_desc.Width != target_desc.Width || source_desc.Height != target_desc.Height ||
        !compatible(source_desc.Format, format)) {
        throw std::runtime_error("Zeph output and swapchain textures disagree");
    }
    check(allocator->Reset(), "Reset presentation allocator");
    check(list->Reset(allocator.Get(), nullptr), "Reset presentation command list");
    auto barrier = transition(target.Get(), D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_DEST);
    list->ResourceBarrier(1, &barrier);
    list->CopyResource(target.Get(), color);
    barrier = transition(target.Get(), D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PRESENT);
    list->ResourceBarrier(1, &barrier);
    if (tag) {
        tag(context, list.Get(), color);
    }
    check(list->Close(), "Close presentation frame");
    ID3D12CommandList* submitted[] = {list.Get()};
    queue->ExecuteCommandLists(_countof(submitted), submitted);
    HRESULT status;
    try {
        mark(context, true);
        status = chain->Present(1, 0);
        mark(context, false);
    } catch (...) {
        check(queue->Signal(fence.Get(), ++copied), "Signal presentation copy");
        throw;
    }
    // The swapchain can hold the back buffer past the copy until Present has queued its work.
    check(queue->Signal(fence.Get(), ++copied), "Signal presentation copy");
    check(status, "Present Zeph frame");
    return status != DXGI_STATUS_OCCLUDED;
}
