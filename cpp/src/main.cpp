#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <iostream>
#include <string>
#include <thread>
#include "render.hpp"
#include "sim.hpp"

#if defined(__APPLE__)
static const char* kOS = "macos";
#elif defined(__linux__)
static const char* kOS = "linux";
#elif defined(_WIN32)
static const char* kOS = "windows";
#else
static const char* kOS = "unknown";
#endif
#if defined(__aarch64__) || defined(_M_ARM64)
static const char* kArch = "aarch64";
#elif defined(__x86_64__) || defined(_M_X64)
static const char* kArch = "x86_64";
#else
static const char* kArch = "unknown";
#endif

int main(int argc, char** argv) {
    long steps = 40000, frameEvery = 400;
    double dt = 0.0005;
    bool animate = false;
    std::string csvPath;

    for (int i = 1; i < argc; ++i) {
        auto need = [&](const char* flag) -> const char* {
            if (i + 1 >= argc) { std::fprintf(stderr, "missing value for %s\n", flag); std::exit(2); }
            return argv[++i];
        };
        if (!std::strcmp(argv[i], "--steps")) steps = std::atol(need("--steps"));
        else if (!std::strcmp(argv[i], "--dt")) dt = std::atof(need("--dt"));
        else if (!std::strcmp(argv[i], "--frame-every")) frameEvery = std::atol(need("--frame-every"));
        else if (!std::strcmp(argv[i], "--animate")) animate = true;
        else if (!std::strcmp(argv[i], "--csv")) csvPath = need("--csv");
        else if (!std::strcmp(argv[i], "-h") || !std::strcmp(argv[i], "--help")) {
            std::puts("Usage: sim-demo [--steps N] [--dt DT] [--frame-every K] [--animate] [--csv out.csv]");
            return 0;
        } else { std::fprintf(stderr, "unknown argument: %s\n", argv[i]); return 2; }
    }
    if (frameEvery <= 0) frameEvery = 1;

    World world = solarSystem();
    const double e0 = world.totalEnergy();

    std::ofstream csv;
    if (!csvPath.empty()) {
        csv.open(csvPath);
        if (!csv) { std::fprintf(stderr, "cannot open %s\n", csvPath.c_str()); return 1; }
        csv << "t";
        for (const auto& b : world.bodies) csv << ',' << b.name << "_x," << b.name << "_y";
        csv << ",energy\n";
    }

    std::printf("N-body simulation (C++): %zu bodies, %ld steps, dt = %g\n", world.bodies.size(), steps, dt);
    std::printf("Platform: %s / %s\n", kOS, kArch);

    const auto start = std::chrono::steady_clock::now();
    for (long step = 0; step <= steps; ++step) {
        if (step % frameEvery == 0) {
            if (csv.is_open()) {
                char buf[64];
                std::snprintf(buf, sizeof buf, "%.6f", world.time);
                csv << buf;
                for (const auto& b : world.bodies) {
                    std::snprintf(buf, sizeof buf, ",%.6f,%.6f", b.pos.x, b.pos.y);
                    csv << buf;
                }
                std::snprintf(buf, sizeof buf, ",%.9f\n", world.totalEnergy());
                csv << buf;
            }
            if (animate) {
                std::printf("\x1b[2J\x1b[H%s", asciiFrame(world, 72, 30, 30.0).c_str());
                std::printf("t = %8.3f   dE/E0 = %+.3e\n", world.time, (world.totalEnergy() - e0) / e0);
                std::fflush(stdout);
                std::this_thread::sleep_for(std::chrono::milliseconds(30));
            }
        }
        if (step < steps) world.step(dt);
    }
    const double secs = std::chrono::duration<double>(std::chrono::steady_clock::now() - start).count();

    if (!animate) std::fputs(asciiFrame(world, 72, 30, 30.0).c_str(), stdout);
    const double e1 = world.totalEnergy();
    std::printf("\nFinal state at t = %.3f:\n", world.time);
    for (const auto& b : world.bodies)
        std::printf("  %-8s r = %7.3f  pos = (%8.3f, %8.3f)\n", b.name.c_str(), b.pos.norm(), b.pos.x, b.pos.y);
    std::printf("Energy: E0 = %.6f, E1 = %.6f, relative drift = %.3e\n", e0, e1, std::fabs((e1 - e0) / e0));
    std::printf("Total momentum: |p| = %.3e\n", world.momentum().norm());
    std::printf("Elapsed: %.2fms (%.0f steps/s)\n", secs * 1e3, steps / secs);
    if (csv.is_open()) std::printf("Trajectory written to %s\n", csvPath.c_str());
    return 0;
}
