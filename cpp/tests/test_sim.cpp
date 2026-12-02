// Minimal dependency-free tests (run via ctest).
#include <cmath>
#include <cstdio>
#include <vector>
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

static void add_body_matches_constructed_world() {
    // A world built incrementally with addBody must evolve exactly like one
    // constructed with all bodies at once (cached accelerations refreshed).
    World ref = solarSystem();
    std::vector<Body> first(ref.bodies.begin(), ref.bodies.end() - 1);
    World inc(first, ref.g, ref.softening);
    inc.addBody(ref.bodies.back());
    for (int i = 0; i < 1000; ++i) { ref.step(0.001); inc.step(0.001); }
    double maxErr = 0.0;
    for (size_t i = 0; i < ref.bodies.size(); ++i)
        maxErr = std::fmax(maxErr, (ref.bodies[i].pos - inc.bodies[i].pos).norm());
    CHECK(inc.bodies.size() == ref.bodies.size() && maxErr == 0.0, "max pos diff %e", maxErr);
}

int main() {
    energy_is_conserved();
    momentum_is_conserved();
    two_body_circular_orbit_keeps_radius();
    add_body_matches_constructed_world();
    std::printf("%s (%d failure(s))\n", failures ? "FAILED" : "PASSED", failures);
    return failures ? 1 : 0;
}
