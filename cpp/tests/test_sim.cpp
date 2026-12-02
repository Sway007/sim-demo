// Minimal dependency-free tests (run via ctest).
#include <cmath>
#include <cstdio>
#include "sim.hpp"

static int failures = 0;
#define CHECK(cond, ...)                                              \
    do {                                                              \
        if (!(cond)) { std::printf("FAIL %s: ", __func__); std::printf(__VA_ARGS__); std::puts(""); ++failures; } \
        else std::printf("ok   %s\n", __func__);                     \
    } while (0)

static void energy_is_conserved() {
    World w = solarSystem();
    const double e0 = w.totalEnergy();
    for (int i = 0; i < 20000; ++i) w.step(0.001);
    const double rel = std::fabs((w.totalEnergy() - e0) / e0);
    CHECK(rel < 1e-5, "relative energy drift %e", rel);
}

static void momentum_is_conserved() {
    World w = solarSystem();
    for (int i = 0; i < 5000; ++i) w.step(0.001);
    CHECK(w.momentum().norm() < 1e-9, "|p| = %e", w.momentum().norm());
}

static void two_body_circular_orbit_keeps_radius() {
    World w({{"A", 1e6, {}, {}, 'A'}, {"B", 1e-6, {10.0, 0.0}, {0.0, std::sqrt(1e6 / 10.0)}, 'B'}}, 1.0, 0.0);
    for (int i = 0; i < 10000; ++i) w.step(1e-5);
    const double r = (w.bodies[1].pos - w.bodies[0].pos).norm();
    CHECK(std::fabs(r - 10.0) < 1e-3, "radius drifted to %f", r);
}

int main() {
    energy_is_conserved();
    momentum_is_conserved();
    two_body_circular_orbit_keeps_radius();
    std::printf("%s (%d failure(s))\n", failures ? "FAILED" : "PASSED", failures);
    return failures ? 1 : 0;
}
