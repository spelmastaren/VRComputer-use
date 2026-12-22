cmake_minimum_required(VERSION 3.22)
project(vrcu CXX)

find_package(OpenXR REQUIRED CONFIG)

add_library(vrcu SHARED xr_room.cpp)
target_compile_features(vrcu PRIVATE cxx_std_17)
target_compile_options(vrcu PRIVATE -Wall -Wextra -Werror -Wno-missing-field-initializers -fvisibility=hidden)
target_link_libraries(vrcu OpenXR::openxr_loader android EGL GLESv3 log)
