#pragma once

#include <windows.h>
#include <d3d12.h>
#include <dxgi1_4.h>
#include <wrl/client.h>
#include <sl.h>

class Swapchain {
public:
    Swapchain(ID3D12Device* device, ID3D12CommandQueue* queue, HWND window,
              PFun_slUpgradeInterface* upgrade, uint32_t width, uint32_t height,
              DXGI_FORMAT format, bool use_factory_proxy);
    ~Swapchain();

    void resize(uint32_t width, uint32_t height);
    bool present(ID3D12Resource* color, void* context, void (*mark)(void*, bool),
                 void (*tag)(void*, ID3D12GraphicsCommandList*, ID3D12Resource*));

private:
    void wait_for_copy();

    DXGI_FORMAT format;
    Microsoft::WRL::ComPtr<IDXGISwapChain3> chain;
    Microsoft::WRL::ComPtr<ID3D12CommandQueue> queue;
    Microsoft::WRL::ComPtr<ID3D12CommandAllocator> allocator;
    Microsoft::WRL::ComPtr<ID3D12GraphicsCommandList> list;
    Microsoft::WRL::ComPtr<ID3D12Fence> fence;
    HANDLE event = nullptr;
    uint64_t copied = 0;
};
