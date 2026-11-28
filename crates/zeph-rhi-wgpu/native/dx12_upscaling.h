#pragma once

#include <windows.h>
#include <d3d12.h>
#include <wrl/client.h>

#include <array>
#include <cstdio>
#include <stdexcept>

namespace zeph_upscaling {

using Microsoft::WRL::ComPtr;

inline void check(HRESULT value, const char* action)
{
    if (FAILED(value)) {
        std::fprintf(stderr, "%s: HRESULT 0x%08lx\n", action, static_cast<unsigned long>(value));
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

static_assert(sizeof(Frame) == 24);

class Submissions {
    struct Submission {
        ComPtr<ID3D12CommandAllocator> allocator;
        ComPtr<ID3D12GraphicsCommandList> list;
        uint64_t completion = 0;
    };

public:
    Submissions(ID3D12Device* device, ID3D12CommandQueue* queue) : device(device), queue(queue)
    {
        check(device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence)), "Create upscale fence");
        event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
        if (!event) throw std::runtime_error("Create upscale fence event");
    }

    ~Submissions() { CloseHandle(event); }
    Submissions(const Submissions&) = delete;
    Submissions& operator=(const Submissions&) = delete;

    ID3D12GraphicsCommandList* begin()
    {
        auto& work = submissions[submitted % submissions.size()];
        wait(work.completion);
        if (work.list) {
            check(work.allocator->Reset(), "Reset upscale allocator");
            check(work.list->Reset(work.allocator.Get(), nullptr), "Reset upscale list");
        } else {
            check(device->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT, IID_PPV_ARGS(&work.allocator)),
                  "Create upscale allocator");
            check(device->CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, work.allocator.Get(), nullptr,
                                            IID_PPV_ARGS(&work.list)), "Create upscale list");
        }
        return work.list.Get();
    }

    void submit()
    {
        auto& work = submissions[submitted % submissions.size()];
        check(work.list->Close(), "Close upscale list");
        ID3D12CommandList* commands[] = {work.list.Get()};
        queue->ExecuteCommandLists(1, commands);
        check(queue->Signal(fence.Get(), submitted + 1), "Signal upscale completion");
        work.completion = ++submitted;
    }

    void drain() { wait(submitted); }

private:
    void wait(uint64_t value)
    {
        const auto completed = fence->GetCompletedValue();
        if (completed == UINT64_MAX) throw std::runtime_error("Upscale device removed");
        if (completed < value) {
            check(fence->SetEventOnCompletion(value, event), "Schedule upscale completion");
            if (WaitForSingleObject(event, 8000) != WAIT_OBJECT_0) {
                throw std::runtime_error("Upscale fence timed out");
            }
        }
    }

    ComPtr<ID3D12Device> device;
    ComPtr<ID3D12CommandQueue> queue;
    ComPtr<ID3D12Fence> fence;
    std::array<Submission, 3> submissions;
    HANDLE event = nullptr;
    uint64_t submitted = 0;
};

}
