#pragma once
// Interactive raylib/raygui front-end for the N-body simulation.
// The physics lives in the `nbody` library (sim.hpp); this file only adds
// presentation state: camera, trails, UI settings and statistics.
#include <array>
#include <cstddef>
#include <string>
#include <vector>
#include "raylib.h"
#include "sim.hpp"

struct GuiOptions {
    int width = 1280;
    int height = 800;
    long frames = -1;           // >0: run this many frames, then exit (smoke test)
    std::string screenshot;     // non-empty: save a PNG of the last frame here
    std::vector<std::array<float, 4>> launches;   // scripted launches: x, y, vx, vy
};

// Fixed-capacity ring buffer of world-space positions for one body.
class Trail {
public:
    explicit Trail(std::size_t capacity = 0) : pts_(capacity) {}
    void push(Vector2 p);
    void clear() { head_ = count_ = 0; }
    std::size_t size() const { return count_; }
    // i = 0 is the oldest stored point, size()-1 the newest.
    Vector2 at(std::size_t i) const;

private:
    std::vector<Vector2> pts_;
    std::size_t head_ = 0, count_ = 0;
};

class App {
public:
    explicit App(const GuiOptions& opt);
    int run();

private:
    // simulation
    void resetSimulation();
    void advance(int steps);          // physics + trail sampling
    void recordFrameStats();          // one drift-chart sample
    void prewarm(double simTime);
    void launchBody(Vector2 worldPos, Vector2 vel);

    // view
    float viewWidth() const;
    Vector2 worldToScreen(Vec2 p) const;
    Vector2 worldToScreen(Vector2 p) const;
    Vector2 screenToWorld(Vector2 s) const;
    void fitView();
    void handleInput();

    // drawing
    void drawScene();
    void drawPanel();
    void drawChart(Rectangle r);
    void drawOverlay();

    static Color bodyColor(const Body& b, std::size_t index);
    static float bodyRadius(double mass);

    GuiOptions opt_;
    World world_;
    double e0_ = 0.0;
    std::vector<Trail> trails_;
    double lastSample_ = 0.0;

    // settings (controlled by the panel)
    bool playing_ = true;
    float speedLog_ = 1.30103f;        // log10(steps per frame), default 20
    float dtLog_ = -3.30103f;          // log10(dt), default 5e-4
    float trailLen_ = 400.0f;          // samples shown per trail
    bool showTrails_ = true;
    bool showLabels_ = true;

    // camera: world point at view centre + pixels per world unit
    Vec2 camCenter_;
    float camScale_ = 10.0f;

    // slingshot
    bool aiming_ = false;
    Vector2 aimStart_{0, 0};           // screen coords of the press point
    int probeCount_ = 0;

    // statistics
    std::vector<float> driftHist_;     // log10|dE/E0| per frame (ring)
    std::size_t driftHead_ = 0, driftCount_ = 0;
    long stepsWindow_ = 0;
    double windowStart_ = 0.0;
    double stepsPerSec_ = 0.0;

    std::vector<Vector3> stars_;       // x, y in [0,1], z = brightness
};
