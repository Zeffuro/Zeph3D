#pragma once

#include <sl.h>
#include <sl_pcl.h>
#include <sl_reflex.h>

class Reflex {
public:
    void configure(PFun_slGetFeatureFunction* get, bool pcl_supported, bool reflex_supported, uint32_t requested);
    uint32_t mode() const { return effective; }
    uint32_t message() const { return ping_message; }
    void begin(const sl::FrameToken& frame, bool ping, bool flash) const;
    void mark(sl::PCLMarker marker, const sl::FrameToken& frame) const;
    void report(uint32_t& frames, uint64_t& latest) const;

private:
    PFun_slReflexSleep* sleep = nullptr;
    PFun_slReflexGetState* state = nullptr;
    PFun_slPCLSetMarker* marker = nullptr;
    uint32_t effective = 0;
    uint32_t ping_message = 0;
    bool flash_supported = false;
};
