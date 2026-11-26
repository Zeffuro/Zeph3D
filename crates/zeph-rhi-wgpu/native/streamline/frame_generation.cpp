#include "frame_generation.h"

#include <cstdio>
#include <stdexcept>
#include <sl_helpers.h>

namespace {

void check(sl::Result result)
{
    if (result != sl::Result::eOk) {
        throw std::runtime_error(sl::getResultAsStr(result));
    }
}

template<typename Func>
Func* function(PFun_slGetFeatureFunction* get, const char* name)
{
    void* address = nullptr;
    check(get(sl::kFeatureDLSS_G, name, address));
    if (!address) {
        throw std::runtime_error(name);
    }
    return reinterpret_cast<Func*>(address);
}

}

FrameGeneration::FrameGeneration(PFun_slGetFeatureFunction* get)
    : set(function<PFun_slDLSSGSetOptions>(get, "slDLSSGSetOptions")),
      state(function<PFun_slDLSSGGetState>(get, "slDLSSGGetState"))
{
    sl::DLSSGState capabilities;
    check(state(viewport, capabilities, nullptr));
    if (capabilities.numFramesToGenerateMax < 1) {
        throw std::runtime_error("Frame Generation cannot insert frames on this adapter");
    }
    min_dimension = capabilities.minWidthOrHeight;
}

void FrameGeneration::set_enabled(bool enable, uint32_t width, uint32_t height)
{
    const bool wanted = enable && !failed && width >= min_dimension && height >= min_dimension;
    if (wanted == active) {
        return;
    }
    sl::DLSSGOptions options;
    options.mode = wanted ? sl::DLSSGMode::eOn : sl::DLSSGMode::eOff;
    options.numFramesToGenerate = 1;
    check(set(viewport, options));
    active = wanted;
}

void FrameGeneration::tag(PFun_slSetTagForFrame* set_tags, const sl::FrameToken& token,
                          ID3D12GraphicsCommandList* commands, ID3D12Resource* color) const
{
    const auto description = color->GetDesc();
    const sl::Extent extent{0, 0, static_cast<uint32_t>(description.Width), description.Height};
    sl::Resource hudless(sl::ResourceType::eTex2d, color, D3D12_RESOURCE_STATE_COPY_SOURCE);
    const sl::ResourceTag tags[] = {
        {&hudless, sl::kBufferTypeHUDLessColor, sl::ResourceLifecycle::eValidUntilPresent, &extent},
    };
    check(set_tags(token, viewport, tags, _countof(tags), commands));
}

void FrameGeneration::present(ID3D12CommandQueue* queue)
{
    sl::DLSSGState reported;
    check(state(viewport, reported, nullptr));
    if (reported.inputsProcessingCompletionFence && reported.lastPresentInputsProcessingCompletionFenceValue) {
        auto* fence = static_cast<ID3D12Fence*>(reported.inputsProcessingCompletionFence);
        if (FAILED(queue->Wait(fence, reported.lastPresentInputsProcessingCompletionFenceValue))) {
            throw std::runtime_error("wait on Frame Generation input fence");
        }
    }
    if (!active) {
        return;
    }
    if (reported.status != sl::DLSSGStatus::eOk) {
        std::fprintf(stderr, "Frame Generation disabled after SDK status 0x%x\n",
                     static_cast<unsigned>(reported.status));
        failed = true;
        set_enabled(false);
    } else if (reported.numFramesActuallyPresented > 1) {
        generated += 1;
    }
}
