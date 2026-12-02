#include "sim.hpp"
#include <cmath>
#include <utility>

World::World(std::vector<Body> b, double g_, double soft)
    : bodies(std::move(b)), g(g_), softening(soft) {
    acc_ = accelerations();
}

std::vector<Vec2> World::accelerations() const {
    const size_t n = bodies.size();
    const double eps2 = softening * softening;
    std::vector<Vec2> acc(n);
    for (size_t i = 0; i < n; ++i) {
        for (size_t j = i + 1; j < n; ++j) {
            const Vec2 d = bodies[j].pos - bodies[i].pos;
            const double r2 = d.norm2() + eps2;
            const double invR3 = 1.0 / (r2 * std::sqrt(r2));
            acc[i] += d * (g * bodies[j].mass * invR3);
            acc[j] += d * (-g * bodies[i].mass * invR3);
        }
    }
    return acc;
}

void World::step(double dt) {
    for (size_t i = 0; i < bodies.size(); ++i) {
        bodies[i].vel += acc_[i] * (0.5 * dt);
        bodies[i].pos += bodies[i].vel * dt;
    }
    acc_ = accelerations();
    for (size_t i = 0; i < bodies.size(); ++i) {
        bodies[i].vel += acc_[i] * (0.5 * dt);
    }
    time += dt;
}

void World::addBody(Body b) {
    bodies.push_back(std::move(b));
    acc_ = accelerations();
}

double World::kineticEnergy() const {
    double k = 0.0;
    for (const auto& b : bodies) k += 0.5 * b.mass * b.vel.norm2();
    return k;
}

double World::potentialEnergy() const {
    const double eps2 = softening * softening;
    double u = 0.0;
    for (size_t i = 0; i < bodies.size(); ++i)
        for (size_t j = i + 1; j < bodies.size(); ++j) {
            const double r = std::sqrt((bodies[j].pos - bodies[i].pos).norm2() + eps2);
            u -= g * bodies[i].mass * bodies[j].mass / r;
        }
    return u;
}

Vec2 World::momentum() const {
    Vec2 p;
    for (const auto& b : bodies) p += b.vel * b.mass;
    return p;
}

World solarSystem() {
    const double g = 1.0, sunM = 1000.0;
    auto orbit = [&](const char* name, double r, double m, char glyph) {
        return Body{name, m, {r, 0.0}, {0.0, std::sqrt(g * sunM / r)}, glyph};
    };
    std::vector<Body> bodies = {
        {"Sun", sunM, {}, {}, '@'},
        orbit("Mercury", 4.0, 0.05, 'm'),
        orbit("Venus", 7.0, 0.8, 'v'),
        orbit("Earth", 10.0, 1.0, 'e'),
        orbit("Mars", 15.0, 0.1, 'r'),
        orbit("Jupiter", 26.0, 30.0, 'J'),
    };
    // Remove net momentum so the centre of mass stays put.
    Vec2 p;
    double totalM = 0.0;
    for (const auto& b : bodies) { p += b.vel * b.mass; totalM += b.mass; }
    for (auto& b : bodies) b.vel = b.vel - p * (1.0 / totalM);
    return World(std::move(bodies), g, 0.01);
}
