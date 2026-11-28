#pragma once

#include "common.h"

#include <sl_dlss.h>

#include <algorithm>
#include <cmath>

namespace zeph_streamline {

struct DlssInput {
    uint32_t width;
    uint32_t height;
};

struct DlssConfiguration {
    sl::DLSSMode mode = sl::DLSSMode::eMaxQuality;
    sl::DLSSPreset preset = sl::DLSSPreset::eDefault;
    uint32_t percent = 0;

    sl::DLSSOptions options(uint32_t width, uint32_t height) const
    {
        sl::DLSSOptions options;
        options.mode = mode;
        options.outputWidth = width;
        options.outputHeight = height;
        options.colorBuffersHDR = sl::Boolean::eTrue;
        options.useAutoExposure = sl::Boolean::eFalse;
        switch (mode) {
        case sl::DLSSMode::eMaxQuality: options.qualityPreset = preset; break;
        case sl::DLSSMode::eBalanced: options.balancedPreset = preset; break;
        case sl::DLSSMode::eMaxPerformance: options.performancePreset = preset; break;
        default: throw std::runtime_error("Unsupported DLSS quality mode");
        }
        return options;
    }

    DlssInput input(const sl::DLSSOptions& options, PFun_slDLSSGetOptimalSettings* query) const
    {
        sl::DLSSOptimalSettings sizes;
        check(query(options, sizes));
        const auto width = options.outputWidth;
        const auto height = options.outputHeight;
        const DlssInput recommended{sizes.optimalRenderWidth, sizes.optimalRenderHeight};
        if (!recommended.width || !recommended.height || recommended.width > width || recommended.height > height) {
            throw std::runtime_error("Invalid DLSS input dimensions for this output");
        }
        if (!percent) {
            return recommended;
        }

        const DlssInput minimum{sizes.renderWidthMin, sizes.renderHeightMin};
        const DlssInput maximum{std::min(sizes.renderWidthMax, width), std::min(sizes.renderHeightMax, height)};
        const auto lower = std::max(static_cast<double>(minimum.width) / width,
                                    static_cast<double>(minimum.height) / height);
        const auto upper = std::min(static_cast<double>(maximum.width) / width,
                                    static_cast<double>(maximum.height) / height);
        if (!minimum.width || !minimum.height || lower > upper) {
            std::fprintf(stderr, "DLSS render scale %u%%: use recommended input %ux%u\n",
                         percent, recommended.width, recommended.height);
            return recommended;
        }
        const auto scale = std::clamp(percent / 100.0, lower, upper);
        const DlssInput selected{
            std::clamp(static_cast<uint32_t>(std::round(width * scale)), minimum.width, maximum.width),
            std::clamp(static_cast<uint32_t>(std::round(height * scale)), minimum.height, maximum.height),
        };
        std::fprintf(stderr, "DLSS render scale %u%%: %ux%u (SDK range %ux%u to %ux%u)\n",
                     percent, selected.width, selected.height,
                     minimum.width, minimum.height, maximum.width, maximum.height);
        return selected;
    }
};

inline bool configure_dlss(DlssConfiguration& configuration, uint32_t mode, uint32_t model, uint32_t percent)
{
    DlssConfiguration next;
    // These values are the Zeph bridge ABI. Map them to named SDK values.
    switch (mode) {
    case 0: next.mode = sl::DLSSMode::eMaxQuality; break;
    case 1: next.mode = sl::DLSSMode::eBalanced; break;
    case 2: next.mode = sl::DLSSMode::eMaxPerformance; break;
    default: return false;
    }
    switch (model) {
    case 0: next.preset = sl::DLSSPreset::eDefault; break;
    case 1: next.preset = sl::DLSSPreset::ePresetJ; break;
    case 2: next.preset = sl::DLSSPreset::ePresetK; break;
    case 3: next.preset = sl::DLSSPreset::ePresetM; break;
    default: return false;
    }
    if (percent > 100) {
        return false;
    }
    next.percent = percent;
    configuration = next;
    return true;
}

}
