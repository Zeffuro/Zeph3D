cmake_minimum_required(VERSION 3.20)
project(zeph_xess LANGUAGES CXX)

if(NOT WIN32 OR NOT MSVC OR NOT CMAKE_SIZEOF_VOID_P EQUAL 8)
    message(FATAL_ERROR "XeSS requires 64-bit Windows and MSVC")
endif()

set(XESS_HEADERS "" CACHE PATH "Directory containing xess_d3d12.h and xess.h")
if(NOT EXISTS "${XESS_HEADERS}/xess_d3d12.h" OR NOT EXISTS "${XESS_HEADERS}/xess.h")
    message(FATAL_ERROR "Set XESS_HEADERS to the Intel SDK's inc/xess directory")
endif()

add_library(zeph_xess SHARED upscale.cpp)
target_compile_features(zeph_xess PRIVATE cxx_std_20)
target_compile_definitions(zeph_xess PRIVATE WIN32_LEAN_AND_MEAN NOMINMAX)
target_include_directories(zeph_xess SYSTEM PRIVATE "${XESS_HEADERS}")
target_compile_options(zeph_xess PRIVATE /W4 /WX)
