#pragma once

#include <d3d12.h>
#include <sl.h>
#include <sl_dlss_g.h>

class FrameGeneration {
public:
    explicit FrameGeneration(PFun_slGetFeatureFunction* get);

    void set_enabled(bool enable, uint32_t width = 0, uint32_t height = 0);
    bool enabled() const { return active; }
    void tag(PFun_slSetTagForFrame* set_tags, const sl::FrameToken& token,
             ID3D12GraphicsCommandList* commands, ID3D12Resource* color) const;
    void present(ID3D12CommandQueue* queue);
    uint64_t generated_frames() const { return generated; }

private:
    PFun_slDLSSGSetOptions* set;
    PFun_slDLSSGGetState* state;
    sl::ViewportHandle viewport{0};
    uint32_t min_dimension = 0;
    uint64_t generated = 0;
    bool active = false;
    bool failed = false;
};
