cmake_minimum_required(VERSION 3.16)
project(sim_demo_cpp LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
if(NOT CMAKE_BUILD_TYPE)
  set(CMAKE_BUILD_TYPE Release)
endif()

add_library(nbody STATIC src/sim.cpp src/render.cpp)
target_include_directories(nbody PUBLIC src)
if(MSVC)
  target_compile_options(nbody PRIVATE /W4)
else()
  target_compile_options(nbody PRIVATE -Wall -Wextra -Wpedantic)
endif()

add_executable(sim-demo src/main.cpp)
target_link_libraries(sim-demo PRIVATE nbody)

enable_testing()
add_executable(sim-tests tests/test_sim.cpp)
target_link_libraries(sim-tests PRIVATE nbody)
add_test(NAME sim-tests COMMAND sim-tests)

# ---------------------------------------------------------------------------
# Optional GUI front-end (raylib + raygui), fetched at configure time.
#   cmake -DSIM_BUILD_GUI=OFF  builds only the CLI and the tests.
# ---------------------------------------------------------------------------
option(SIM_BUILD_GUI "Build the raylib/raygui front-end (sim-gui)" ON)

if(SIM_BUILD_GUI)
  enable_language(C)   # raylib and raygui are C libraries
  include(FetchContent)
  set(FETCHCONTENT_QUIET ON)

  # raylib: library only, no examples/games, static, desktop GLFW backend.
  set(BUILD_EXAMPLES OFF CACHE BOOL "" FORCE)
  set(BUILD_GAMES OFF CACHE BOOL "" FORCE)
  set(BUILD_SHARED_LIBS OFF CACHE BOOL "" FORCE)
  set(PLATFORM Desktop CACHE STRING "" FORCE)
  set(CUSTOMIZE_BUILD OFF CACHE BOOL "" FORCE)
  FetchContent_Declare(raylib
    GIT_REPOSITORY https://github.com/raysan5/raylib.git
    GIT_TAG 5.5
    GIT_SHALLOW TRUE)

  # raygui: header-only (no top-level CMakeLists.txt, so MakeAvailable only
  # downloads it).
  FetchContent_Declare(raygui
    GIT_REPOSITORY https://github.com/raysan5/raygui.git
    GIT_TAG 4.0
    GIT_SHALLOW TRUE)
  FetchContent_MakeAvailable(raylib raygui)

  # raygui's implementation is third-party code: compile it in its own
  # translation unit without our strict warning flags.
  add_library(raygui_impl STATIC gui/raygui_impl.c)
  target_include_directories(raygui_impl SYSTEM PUBLIC
    ${raygui_SOURCE_DIR}/src ${raygui_SOURCE_DIR}/styles)
  target_include_directories(raygui_impl PUBLIC gui)
  target_link_libraries(raygui_impl PUBLIC raylib)
  if(NOT MSVC)
    target_compile_options(raygui_impl PRIVATE -w)
  endif()

  add_executable(sim-gui gui/main_gui.cpp gui/app.cpp)
  target_link_libraries(sim-gui PRIVATE nbody raygui_impl raylib)
  if(MSVC)
    target_compile_options(sim-gui PRIVATE /W4)
  else()
    target_compile_options(sim-gui PRIVATE -Wall -Wextra -Wpedantic)
  endif()
  if(APPLE)
    target_link_libraries(sim-gui PRIVATE "-framework Cocoa" "-framework IOKit" "-framework CoreVideo" "-framework OpenGL")
  endif()
endif()
