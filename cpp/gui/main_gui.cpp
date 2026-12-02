// sim-gui: interactive raylib/raygui viewer for the N-body simulation.
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <string>
#include <system_error>
#include "app.hpp"

static void usage() {
    std::puts(
        "Usage: sim-gui [--frames N] [--screenshot out.png] [--size WxH] [--launch X,Y,VX,VY]\n"
        "\n"
        "Interactive N-body viewer (Velocity Verlet, toy solar system).\n"
        "  --frames N          run N frames with the simulation playing, then exit\n"
        "                      (trails are pre-warmed first; for smoke tests)\n"
        "  --screenshot FILE   save a PNG of the last frame (implies --frames 60\n"
        "                      if --frames is not given)\n"
        "  --size WxH          initial window size (default 1280x800)\n"
        "  --launch X,Y,VX,VY  launch a probe at start-up (world units; repeatable,\n"
        "                      scripted equivalent of a slingshot drag)\n"
        "  -h, --help          show this help\n"
        "\n"
        "Controls: Space play/pause, R reset view, T trails, L labels,\n"
        "wheel zoom, right/middle-drag pan, left-drag launch a body.");
}

int main(int argc, char** argv) {
    GuiOptions opt;
    for (int i = 1; i < argc; ++i) {
        auto need = [&](const char* flag) -> const char* {
            if (i + 1 >= argc) { std::fprintf(stderr, "missing value for %s\n", flag); std::exit(2); }
            return argv[++i];
        };
        if (!std::strcmp(argv[i], "--frames")) {
            opt.frames = std::atol(need("--frames"));
            if (opt.frames <= 0) { std::fprintf(stderr, "--frames must be positive\n"); return 2; }
        } else if (!std::strcmp(argv[i], "--screenshot")) {
            opt.screenshot = need("--screenshot");
        } else if (!std::strcmp(argv[i], "--size")) {
            const char* v = need("--size");
            if (std::sscanf(v, "%dx%d", &opt.width, &opt.height) != 2 || opt.width < 320 || opt.height < 240) {
                std::fprintf(stderr, "bad --size '%s' (expected WxH)\n", v);
                return 2;
            }
        } else if (!std::strcmp(argv[i], "--launch")) {
            const char* v = need("--launch");
            std::array<float, 4> l{};
            if (std::sscanf(v, "%f,%f,%f,%f", &l[0], &l[1], &l[2], &l[3]) != 4) {
                std::fprintf(stderr, "bad --launch '%s' (expected X,Y,VX,VY)\n", v);
                return 2;
            }
            opt.launches.push_back(l);
        } else if (!std::strcmp(argv[i], "-h") || !std::strcmp(argv[i], "--help")) {
            usage();
            return 0;
        } else {
            std::fprintf(stderr, "unknown argument: %s\n", argv[i]);
            usage();
            return 2;
        }
    }
    if (!opt.screenshot.empty()) {
        if (opt.frames <= 0) opt.frames = 60;
        // Resolve before the window opens, in case the platform layer changes
        // the working directory (e.g. GLFW inside a macOS app bundle).
        std::error_code ec;
        const auto abs = std::filesystem::absolute(opt.screenshot, ec);
        if (!ec) opt.screenshot = abs.string();
    }
    App app(opt);
    return app.run();
}
