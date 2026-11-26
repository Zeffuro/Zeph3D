cmake_minimum_required(VERSION 3.20)
project(zeph_fidelityfx LANGUAGES CXX)

if(NOT WIN32 OR NOT MSVC OR NOT CMAKE_SIZEOF_VOID_P EQUAL 8)
    message(FATAL_ERROR "FidelityFX requires 64-bit Windows and MSVC")
endif()

set(FIDELITYFX_KIT "" CACHE PATH "Path to the SDK's Kits/FidelityFX directory")
if(NOT EXISTS "${FIDELITYFX_KIT}/upscalers/include/ffx_upscale.h")
    message(FATAL_ERROR "Set FIDELITYFX_KIT to the AMD FidelityFX SDK kit directory")
endif()

add_library(zeph_fidelityfx SHARED upscale.cpp)
target_compile_features(zeph_fidelityfx PRIVATE cxx_std_20)
target_compile_definitions(zeph_fidelityfx PRIVATE WIN32_LEAN_AND_MEAN NOMINMAX _WINDOWS)
target_include_directories(zeph_fidelityfx SYSTEM PRIVATE "${FIDELITYFX_KIT}")
target_compile_options(zeph_fidelityfx PRIVATE /W4 /WX)
