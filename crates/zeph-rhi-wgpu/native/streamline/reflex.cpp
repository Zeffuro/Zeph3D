#include <windows.h>

#include "reflex.h"

#include <sl_helpers.h>
#include <algorithm>
#include <stdexcept>

namespace {

void check(sl::Result result)
{
    if (result != sl::Result::eOk) {
        throw std::runtime_error(sl::getResultAsStr(result));
    }
}

template<typename Func>
Func* function(PFun_slGetFeatureFunction* get, sl::Feature feature, const char* name)
{
    void* address = nullptr;
    check(get(feature, name, address));
    if (!address) {
        throw std::runtime_error(name);
    }
    return reinterpret_cast<Func*>(address);
}

}

void Reflex::configure(PFun_slGetFeatureFunction* get, bool pcl_supported, bool reflex_supported, uint32_t requested)
{
    if (pcl_supported) {
        sl::PCLOptions options;
        options.idThread = GetCurrentThreadId();
        check(function<PFun_slPCLSetOptions>(get, sl::kFeaturePCL, "slPCLSetOptions")(options));
        sl::PCLState pcl;
        check(function<PFun_slPCLGetState>(get, sl::kFeaturePCL, "slPCLGetState")(pcl));
        ping_message = pcl.statsWindowMessage;
        marker = function<PFun_slPCLSetMarker>(get, sl::kFeaturePCL, "slPCLSetMarker");
    }
    if (pcl_supported && reflex_supported) {
        state = function<PFun_slReflexGetState>(get, sl::kFeatureReflex, "slReflexGetState");
        sleep = function<PFun_slReflexSleep>(get, sl::kFeatureReflex, "slReflexSleep");
        sl::ReflexState caps;
        check(state(caps));
        flash_supported = caps.flashIndicatorDriverControlled;
        sl::ReflexOptions options;
        if (caps.lowLatencyAvailable && requested <= sl::eLowLatencyWithBoost) {
            options.mode = static_cast<sl::ReflexMode>(requested);
        }
        check(function<PFun_slReflexSetOptions>(get, sl::kFeatureReflex, "slReflexSetOptions")(options));
        effective = static_cast<uint32_t>(options.mode);
    }
}

void Reflex::begin(const sl::FrameToken& frame, bool ping, bool flash) const
{
    if (sleep) {
        check(sleep(frame));
    }
    if (ping) {
        mark(sl::PCLMarker::ePCLatencyPing, frame);
    }
    if (flash && flash_supported) {
        mark(sl::PCLMarker::eTriggerFlash, frame);
    }
    mark(sl::PCLMarker::eSimulationStart, frame);
}

void Reflex::mark(sl::PCLMarker event, const sl::FrameToken& frame) const
{
    if (marker) {
        check(marker(event, frame));
    }
}

void Reflex::report(uint32_t& frames, uint64_t& latest) const
{
    frames = 0;
    latest = 0;
    if (!state) {
        return;
    }
    sl::ReflexState reports;
    check(state(reports));
    if (reports.latencyReportAvailable) {
        for (const auto& frame : reports.frameReport) {
            if (frame.simStartTime && frame.simEndTime >= frame.simStartTime &&
                frame.renderSubmitStartTime >= frame.simEndTime &&
                frame.renderSubmitEndTime >= frame.renderSubmitStartTime &&
                frame.presentStartTime >= frame.renderSubmitEndTime &&
                frame.presentEndTime >= frame.presentStartTime) {
                ++frames;
                latest = std::max(latest, frame.frameID);
            }
        }
    }
}
