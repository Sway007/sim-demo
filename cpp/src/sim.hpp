#pragma once
// 2D N-body gravity simulation.
//   a_i = sum_j G * m_j * (r_j - r_i) / (|r_j - r_i|^2 + eps^2)^(3/2)
// Integrated with Velocity Verlet (symplectic, 2nd order): energy oscillates
// but does not drift, which the tests verify.
#include <string>
#include <vector>
#include "vec2.hpp"

struct Body {
    std::string name;
    double mass;
    Vec2 pos;
    Vec2 vel;
    char glyph;
};

class World {
public:
    World(std::vector<Body> bodies, double g, double softening);

    void step(double dt);
    double kineticEnergy() const;
    double potentialEnergy() const;
    double totalEnergy() const { return kineticEnergy() + potentialEnergy(); }
    Vec2 momentum() const;
    // Append a body and refresh the cached accelerations so the next step()
    // stays a correct Velocity Verlet step.
    void addBody(Body b);

    std::vector<Body> bodies;
    double g;
    double softening;
    double time = 0.0;

private:
    std::vector<Vec2> accelerations() const;
    std::vector<Vec2> acc_;
};

World solarSystem();
