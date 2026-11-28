#pragma once

#include <windows.h>
#include <sl.h>
#include <sl_helpers.h>

#include <atomic>
#include <cstdio>
#include <filesystem>
#include <stdexcept>

namespace zeph_streamline {

class SessionLease {
public:
    SessionLease()
    {
        if (occupied.test_and_set(std::memory_order_acquire)) {
            throw std::runtime_error("Streamline is already in use in this process");
        }
    }

    SessionLease(const SessionLease&) = delete;
    SessionLease& operator=(const SessionLease&) = delete;

    ~SessionLease() { occupied.clear(std::memory_order_release); }

private:
    inline static std::atomic_flag occupied{};
};

inline void check(sl::Result result)
{
    if (result != sl::Result::eOk) {
        throw std::runtime_error(sl::getResultAsStr(result));
    }
}

inline void log_message(sl::LogType type, const char* message)
{
    if (type != sl::LogType::eInfo) {
        std::fprintf(stderr, "%s", message);
    }
}

HMODULE load_interposer(const std::filesystem::path& directory);

template<typename Function>
Function* function(HMODULE library, const char* name)
{
    const auto address = GetProcAddress(library, name);
    if (!address) {
        throw std::runtime_error(name);
    }
    return reinterpret_cast<Function*>(address);
}

template<typename Function>
Function* sr_function(PFun_slGetFeatureFunction* get_feature_function, const char* name)
{
    void* address = nullptr;
    check(get_feature_function(sl::kFeatureDLSS, name, address));
    if (!address) {
        throw std::runtime_error(name);
    }
    return reinterpret_cast<Function*>(address);
}

struct Camera {
    float projection[4][4];
    float inverse_projection[4][4];
    float previous_from_current[4][4];
    float current_from_previous[4][4];
    float position[4];
    float forward[4];
    float up[4];
    float right[4];
    float jitter[2];
    float near_plane;
    float fov;
    uint32_t reset;
};

static_assert(sizeof(Camera) == 340);

inline void matrix(sl::float4x4& target, const float (&source)[4][4])
{
    for (uint32_t row = 0; row < 4; ++row) {
        target[row] = {source[row][0], source[row][1], source[row][2], source[row][3]};
    }
}

inline sl::Constants constants(const Camera& camera, uint32_t input_width, uint32_t input_height,
                               uint32_t output_width, uint32_t output_height)
{
    sl::Constants c;
    matrix(c.cameraViewToClip, camera.projection);
    matrix(c.clipToCameraView, camera.inverse_projection);
    matrix(c.clipToPrevClip, camera.previous_from_current);
    matrix(c.prevClipToClip, camera.current_from_previous);
    c.cameraPos = {camera.position[0], camera.position[1], camera.position[2]};
    c.cameraFwd = {camera.forward[0], camera.forward[1], camera.forward[2]};
    c.cameraUp = {camera.up[0], camera.up[1], camera.up[2]};
    c.cameraRight = {camera.right[0], camera.right[1], camera.right[2]};
    c.cameraNear = camera.near_plane;
    c.cameraFar = 100000.0f;
    c.cameraFOV = camera.fov;
    c.cameraAspectRatio = static_cast<float>(output_width) / output_height;
    c.cameraPinholeOffset = {0, 0};
    c.jitterOffset = {camera.jitter[0], camera.jitter[1]};
    c.mvecScale = {1.0f / input_width, 1.0f / input_height};
    c.depthInverted = c.cameraMotionIncluded = sl::Boolean::eTrue;
    c.motionVectors3D = c.orthographicProjection = sl::Boolean::eFalse;
    c.reset = camera.reset ? sl::Boolean::eTrue : sl::Boolean::eFalse;
    return c;
}

}
