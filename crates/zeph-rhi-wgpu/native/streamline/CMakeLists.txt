cmake_minimum_required(VERSION 3.21)
project(zeph_streamline LANGUAGES CXX)

if(NOT WIN32 OR NOT MSVC OR NOT CMAKE_SIZEOF_VOID_P EQUAL 8)
    message(FATAL_ERROR "The Streamline bridge requires 64-bit Windows and MSVC")
endif()

set(STREAMLINE_SDK "" CACHE PATH "Directory containing the Streamline SDK include folder")
if(NOT EXISTS "${STREAMLINE_SDK}/include/sl_dlss.h")
    message(FATAL_ERROR "Set STREAMLINE_SDK to an extracted Streamline SDK")
endif()

add_library(zeph_streamline SHARED dlss.cpp frame_generation.cpp present.cpp reflex.cpp vulkan.cpp)
set_property(TARGET zeph_streamline PROPERTY MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
target_compile_features(zeph_streamline PRIVATE cxx_std_20)
target_compile_definitions(zeph_streamline PRIVATE WIN32_LEAN_AND_MEAN NOMINMAX)
target_include_directories(zeph_streamline SYSTEM PRIVATE "${STREAMLINE_SDK}/include")
target_link_libraries(zeph_streamline PRIVATE dxgi user32)
install(TARGETS zeph_streamline RUNTIME DESTINATION .)
