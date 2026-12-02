#include "app.hpp"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <random>

#include "raygui.h"
#include "raygui_style.h"
#include "rlgl.h"

namespace {

constexpr float kPanelWidth = 340.0f;
constexpr float kPad = 14.0f;
constexpr std::size_t kTrailCapacity = 2000;   // max trail length slider
constexpr double kTrailInterval = 0.02;        // sim time between trail samples
constexpr std::size_t kDriftCapacity = 600;    // ~10 s of frames at 60 FPS
constexpr double kProbeMass = 0.5;
constexpr float kLaunchGain = 2.0f;            // velocity per world unit of drag
constexpr float kMinDtLog = -4.0f;             // 1e-4
constexpr float kMaxDtLog = -2.30103f;         // 5e-3
constexpr float kMaxSpeedLog = 2.69897f;       // 500 steps/frame

const Color kBackground{10, 12, 20, 255};
const Color kPanelBg{24, 26, 34, 255};
const Color kText{220, 224, 232, 255};
const Color kDim{140, 146, 160, 255};
const Color kAccent{102, 191, 255, 255};

Font uiFont() { return GuiGetFont(); }

void text(const char* s, float x, float y, Color c, float size = 16.0f) {
    DrawTextEx(uiFont(), s, {std::round(x), std::round(y)}, size, 1.0f, c);
}

float textWidth(const char* s, float size = 16.0f) {
    return MeasureTextEx(uiFont(), s, size, 1.0f).x;
}

void textRight(const char* s, float right, float y, Color c, float size = 16.0f) {
    text(s, right - textWidth(s, size), y, c, size);
}

int stepsFromLog(float lg) { return std::max(1, static_cast<int>(std::lround(std::pow(10.0f, lg)))); }

}  // namespace

// ---------------------------------------------------------------- Trail ----

void Trail::push(Vector2 p) {
    if (pts_.empty()) return;
    pts_[head_] = p;
    head_ = (head_ + 1) % pts_.size();
    if (count_ < pts_.size()) ++count_;
}

Vector2 Trail::at(std::size_t i) const {
    const std::size_t start = (head_ + pts_.size() - count_) % pts_.size();
    return pts_[(start + i) % pts_.size()];
}

// ------------------------------------------------------------------ App ----

App::App(const GuiOptions& opt) : opt_(opt), world_(solarSystem()), driftHist_(kDriftCapacity) {
    std::mt19937 rng(12345);
    std::uniform_real_distribution<float> u(0.0f, 1.0f);
    for (int i = 0; i < 260; ++i) stars_.push_back({u(rng), u(rng), 0.15f + 0.5f * u(rng) * u(rng)});
    resetSimulation();
}

void App::resetSimulation() {
    world_ = solarSystem();
    e0_ = world_.totalEnergy();
    trails_.assign(world_.bodies.size(), Trail(kTrailCapacity));
    for (std::size_t i = 0; i < world_.bodies.size(); ++i)
        trails_[i].push({static_cast<float>(world_.bodies[i].pos.x), static_cast<float>(world_.bodies[i].pos.y)});
    lastSample_ = world_.time;
    driftHead_ = driftCount_ = 0;
    probeCount_ = 0;
    aiming_ = false;
}

void App::advance(int steps) {
    const double dt = std::pow(10.0, static_cast<double>(dtLog_));
    for (int s = 0; s < steps; ++s) {
        world_.step(dt);
        if (world_.time - lastSample_ >= kTrailInterval) {
            lastSample_ = world_.time;
            for (std::size_t i = 0; i < world_.bodies.size(); ++i)
                trails_[i].push({static_cast<float>(world_.bodies[i].pos.x),
                                 static_cast<float>(world_.bodies[i].pos.y)});
        }
    }
    stepsWindow_ += steps;
}

void App::recordFrameStats() {
    const double rel = std::fabs((world_.totalEnergy() - e0_) / e0_);
    driftHist_[driftHead_] = static_cast<float>(std::log10(std::max(rel, 1e-16)));
    driftHead_ = (driftHead_ + 1) % kDriftCapacity;
    driftCount_ = std::min(driftCount_ + 1, kDriftCapacity);
}

void App::prewarm(double simTime) {
    const int perFrame = stepsFromLog(speedLog_);
    const double dt = std::pow(10.0, static_cast<double>(dtLog_));
    const long frames = static_cast<long>(simTime / (dt * perFrame));
    for (long f = 0; f < frames; ++f) {
        advance(perFrame);
        recordFrameStats();
    }
    stepsWindow_ = 0;
}

void App::launchBody(Vector2 worldPos, Vector2 vel) {
    ++probeCount_;
    Body b{"Probe " + std::to_string(probeCount_), kProbeMass, {worldPos.x, worldPos.y}, {vel.x, vel.y}, '*'};
    world_.addBody(std::move(b));
    trails_.emplace_back(kTrailCapacity);
    trails_.back().push(worldPos);
    // New total energy: re-take the baseline so drift stays meaningful.
    e0_ = world_.totalEnergy();
    driftHead_ = driftCount_ = 0;
}

// ----------------------------------------------------------------- view ----

float App::viewWidth() const { return std::max(100.0f, static_cast<float>(GetScreenWidth()) - kPanelWidth); }

Vector2 App::worldToScreen(Vec2 p) const {
    const float cx = viewWidth() * 0.5f, cy = static_cast<float>(GetScreenHeight()) * 0.5f;
    return {cx + static_cast<float>(p.x - camCenter_.x) * camScale_,
            cy - static_cast<float>(p.y - camCenter_.y) * camScale_};
}

Vector2 App::worldToScreen(Vector2 p) const { return worldToScreen(Vec2{p.x, p.y}); }

Vector2 App::screenToWorld(Vector2 s) const {
    const float cx = viewWidth() * 0.5f, cy = static_cast<float>(GetScreenHeight()) * 0.5f;
    return {static_cast<float>(camCenter_.x) + (s.x - cx) / camScale_,
            static_cast<float>(camCenter_.y) - (s.y - cy) / camScale_};
}

void App::fitView() {
    // Fit Jupiter's orbit (the outermost planet) with a margin.
    double rMax = 1.0;
    for (const auto& b : world_.bodies)
        if (b.name == "Jupiter") rMax = b.pos.norm();
    if (rMax <= 1.0)
        for (const auto& b : world_.bodies) rMax = std::max(rMax, b.pos.norm());
    const float half = 0.5f * std::min(viewWidth(), static_cast<float>(GetScreenHeight()));
    camCenter_ = Vec2{};
    camScale_ = (half - 30.0f) / static_cast<float>(rMax);
}

void App::handleInput() {
    const Vector2 mouse = GetMousePosition();
    const bool inView = mouse.x < viewWidth();

    if (IsKeyPressed(KEY_SPACE)) playing_ = !playing_;
    if (IsKeyPressed(KEY_R)) fitView();
    if (IsKeyPressed(KEY_T)) showTrails_ = !showTrails_;
    if (IsKeyPressed(KEY_L)) showLabels_ = !showLabels_;

    // Zoom around the cursor: keep the world point under it fixed.
    const float wheel = GetMouseWheelMove();
    if (inView && wheel != 0.0f) {
        const Vector2 before = screenToWorld(mouse);
        camScale_ = std::clamp(camScale_ * std::pow(1.15f, wheel), 0.2f, 5000.0f);
        const Vector2 after = screenToWorld(mouse);
        camCenter_.x += before.x - after.x;
        camCenter_.y += before.y - after.y;
    }

    // Pan with right or middle drag.
    if (IsMouseButtonDown(MOUSE_BUTTON_RIGHT) || IsMouseButtonDown(MOUSE_BUTTON_MIDDLE)) {
        const Vector2 d = GetMouseDelta();
        camCenter_.x -= d.x / camScale_;
        camCenter_.y += d.y / camScale_;
    }

    // Slingshot: press on empty space, drag, release to launch.
    if (inView && IsMouseButtonPressed(MOUSE_BUTTON_LEFT)) {
        aiming_ = true;
        aimStart_ = mouse;
    }
    if (aiming_ && IsMouseButtonReleased(MOUSE_BUTTON_LEFT)) {
        aiming_ = false;
        const Vector2 p = screenToWorld(aimStart_);
        const Vector2 q = screenToWorld(mouse);
        launchBody(p, {(q.x - p.x) * kLaunchGain, (q.y - p.y) * kLaunchGain});
    }
}

// -------------------------------------------------------------- drawing ----

Color App::bodyColor(const Body& b, std::size_t index) {
    static const struct { const char* name; Color c; } named[] = {
        {"Sun", {255, 204, 64, 255}},   {"Mercury", {176, 176, 184, 255}}, {"Venus", {236, 210, 140, 255}},
        {"Earth", {80, 156, 255, 255}}, {"Mars", {232, 92, 64, 255}},     {"Jupiter", {226, 150, 92, 255}},
    };
    for (const auto& n : named)
        if (b.name == n.name) return n.c;
    static const Color probes[] = {{80, 230, 200, 255}, {230, 110, 230, 255}, {160, 230, 90, 255},
                                   {250, 250, 130, 255}, {130, 170, 255, 255}};
    return probes[index % (sizeof probes / sizeof probes[0])];
}

float App::bodyRadius(double mass) {
    return 2.5f + 2.2f * static_cast<float>(std::log10(1.0 + 20.0 * std::max(mass, 0.0)));
}

void App::drawScene() {
    const float vw = viewWidth(), vh = static_cast<float>(GetScreenHeight());
    for (const auto& s : stars_)
        DrawPixelV({s.x * vw, s.y * vh}, Fade(WHITE, s.z));

    const int len = static_cast<int>(trailLen_);
    if (showTrails_) {
        for (std::size_t i = 0; i < trails_.size(); ++i) {
            const Trail& t = trails_[i];
            const std::size_t n = std::min<std::size_t>(t.size(), static_cast<std::size_t>(len));
            if (n < 1) continue;
            const Color c = bodyColor(world_.bodies[i], i);
            const std::size_t first = t.size() - n;
            Vector2 prev = worldToScreen(t.at(first));
            for (std::size_t k = 1; k <= n; ++k) {
                // Last segment connects the newest sample to the live position.
                const Vector2 cur = k < n ? worldToScreen(t.at(first + k)) : worldToScreen(world_.bodies[i].pos);
                const float age = static_cast<float>(k) / static_cast<float>(n);   // 0 old .. 1 new
                DrawLineEx(prev, cur, 1.0f + 1.0f * age, Fade(c, 0.10f + 0.75f * age * age));
                prev = cur;
            }
        }
    }

    for (std::size_t i = 0; i < world_.bodies.size(); ++i) {
        const Body& b = world_.bodies[i];
        const Vector2 s = worldToScreen(b.pos);
        if (s.x < -50 || s.y < -50 || s.x > vw + 50 || s.y > vh + 50) continue;
        const Color c = bodyColor(b, i);
        const float r = bodyRadius(b.mass);
        if (b.name == "Sun") {
            DrawCircleV(s, r * 2.6f, Fade(c, 0.06f));
            DrawCircleV(s, r * 1.7f, Fade(c, 0.12f));
        }
        DrawCircleV(s, r, c);
        if (showLabels_)
            text(b.name.c_str(), s.x + r + 4.0f, s.y - r - 12.0f, Fade(kText, 0.85f));
    }
}

void App::drawOverlay() {
    const float vh = static_cast<float>(GetScreenHeight());
    const Vector2 mouse = GetMousePosition();

    if (aiming_) {
        const Vector2 a = aimStart_, b = mouse;
        const float dx = b.x - a.x, dy = b.y - a.y, len = std::sqrt(dx * dx + dy * dy);
        DrawCircleLinesV(a, bodyRadius(kProbeMass) + 2.0f, kAccent);
        if (len > 2.0f) {
            DrawLineEx(a, b, 2.0f, kAccent);
            const float ux = dx / len, uy = dy / len, h = std::min(14.0f, len * 0.5f);
            DrawTriangle(b, {b.x - ux * h - uy * h * 0.5f, b.y - uy * h + ux * h * 0.5f},
                         {b.x - ux * h + uy * h * 0.5f, b.y - uy * h - ux * h * 0.5f}, kAccent);
            char buf[48];
            std::snprintf(buf, sizeof buf, "v = %.2f", len / camScale_ * kLaunchGain);
            text(buf, b.x + 10.0f, b.y + 6.0f, kAccent);
        }
    }

    // Top-left status.
    char buf[96];
    std::snprintf(buf, sizeof buf, "%s   t = %.2f", playing_ ? "RUNNING" : "PAUSED", world_.time);
    text(buf, 16, 14, playing_ ? kAccent : Color{255, 180, 80, 255});

    // Scale bar (bottom-left): pick a 1/2/5 x 10^k length near 120 px.
    const double target = 120.0 / camScale_;
    const double p10 = std::pow(10.0, std::floor(std::log10(target)));
    double nice = p10;
    for (double m : {1.0, 2.0, 5.0, 10.0})
        if (m * p10 <= target) nice = m * p10;
    const float px = static_cast<float>(nice) * camScale_;
    const float y = vh - 46.0f;
    DrawLineEx({16, y}, {16 + px, y}, 2.0f, kDim);
    DrawLineEx({16, y - 5}, {16, y + 5}, 2.0f, kDim);
    DrawLineEx({16 + px, y - 5}, {16 + px, y + 5}, 2.0f, kDim);
    std::snprintf(buf, sizeof buf, "%g units", nice);
    text(buf, 22 + px, y - 8, kDim);

    text("Left-drag: launch body   Right/Middle-drag: pan   Wheel: zoom   R: reset view", 16, vh - 26, kDim);
}

void App::drawChart(Rectangle r) {
    DrawRectangleRec(r, {14, 16, 24, 255});
    DrawRectangleLinesEx(r, 1.0f, {60, 64, 78, 255});
    if (driftCount_ < 2) {
        text("collecting...", r.x + 10, r.y + r.height * 0.5f - 8, kDim);
        return;
    }
    float lo = 1e9f, hi = -1e9f;
    for (std::size_t i = 0; i < driftCount_; ++i) {
        const float v = driftHist_[(driftHead_ + kDriftCapacity - driftCount_ + i) % kDriftCapacity];
        lo = std::min(lo, v);
        hi = std::max(hi, v);
    }
    lo = std::floor(lo);
    hi = std::ceil(hi);
    if (hi - lo < 2.0f) lo = hi - 2.0f;

    const float labelW = 44.0f;
    const Rectangle plot{r.x + labelW, r.y + 8, r.width - labelW - 8, r.height - 16};
    const int decades = static_cast<int>(hi - lo);
    const int stepDec = decades > 6 ? 2 : 1;
    char buf[16];
    for (int d = static_cast<int>(lo); d <= static_cast<int>(hi); d += stepDec) {
        const float y = plot.y + plot.height * (hi - static_cast<float>(d)) / (hi - lo);
        DrawLineV({plot.x, y}, {plot.x + plot.width, y}, {44, 48, 60, 255});
        std::snprintf(buf, sizeof buf, "1e%d", d);
        textRight(buf, plot.x - 6, y - 8, kDim);
    }

    Vector2 prev{};
    for (std::size_t i = 0; i < driftCount_; ++i) {
        const float v = driftHist_[(driftHead_ + kDriftCapacity - driftCount_ + i) % kDriftCapacity];
        const float x = plot.x + plot.width * static_cast<float>(i) / static_cast<float>(kDriftCapacity - 1);
        const float y = plot.y + plot.height * (hi - v) / (hi - lo);
        const Vector2 cur{x, y};
        if (i > 0) DrawLineV(prev, cur, kAccent);
        prev = cur;
    }
}

void App::drawPanel() {
    const float W = static_cast<float>(GetScreenWidth()), H = static_cast<float>(GetScreenHeight());
    const float x0 = W - kPanelWidth;
    const float x = x0 + kPad, w = kPanelWidth - 2 * kPad;
    DrawRectangleRec({x0, 0, kPanelWidth, H}, kPanelBg);
    DrawLineEx({x0, 0}, {x0, H}, 1.0f, {60, 64, 78, 255});

    float y = 14;
    text("N-BODY SIMULATION", x, y, kText, 16);
    textRight("Velocity Verlet", x + w, y, kDim);
    y += 30;

    // Buttons.
    const float gap = 8, bw3 = (w - 2 * gap) / 3, bh = 30;
    if (GuiButton({x, y, bw3, bh}, playing_ ? "#132#Pause" : "#131#Play")) playing_ = !playing_;
    if (GuiButton({x + bw3 + gap, y, bw3, bh}, "#134#Step")) {
        playing_ = false;
        advance(stepsFromLog(speedLog_));
    }
    if (GuiButton({x + 2 * (bw3 + gap), y, bw3, bh}, "#211#Reset")) resetSimulation();
    y += bh + gap;
    const float bw2 = (w - gap) / 2;
    if (GuiButton({x, y, bw2, bh}, "#107#Reset view (R)")) fitView();
    if (GuiButton({x + bw2 + gap, y, bw2, bh}, "#143#Clear trails"))
        for (auto& t : trails_) t.clear();
    y += bh + 16;

    // Sliders: label column, track, value column.
    GuiLine({x, y, w, 12}, "Controls");
    y += 22;
    const float labelW = 66, valueW = 70, sh = 18;
    const Rectangle track{x + labelW, 0, w - labelW - valueW, sh};
    char buf[64];

    std::snprintf(buf, sizeof buf, "%d st/fr", stepsFromLog(speedLog_));
    GuiSliderBar({track.x, y, track.width, sh}, "Speed", buf, &speedLog_, 0.0f, kMaxSpeedLog);
    y += sh + 12;
    std::snprintf(buf, sizeof buf, "%.1e", std::pow(10.0, static_cast<double>(dtLog_)));
    GuiSliderBar({track.x, y, track.width, sh}, "dt", buf, &dtLog_, kMinDtLog, kMaxDtLog);
    y += sh + 12;
    std::snprintf(buf, sizeof buf, "%d pts", static_cast<int>(trailLen_));
    GuiSliderBar({track.x, y, track.width, sh}, "Trail len", buf, &trailLen_, 10.0f, static_cast<float>(kTrailCapacity));
    y += sh + 14;
    GuiCheckBox({x, y, 18, 18}, "Trails (T)", &showTrails_);
    GuiCheckBox({x + w * 0.5f, y, 18, 18}, "Labels (L)", &showLabels_);
    y += 18 + 18;

    // Statistics.
    GuiLine({x, y, w, 12}, "Statistics");
    y += 22;
    const double e = world_.totalEnergy();
    const double rel = std::fabs((e - e0_) / e0_);
    struct Row { const char* label; std::string value; };
    auto fmt = [&](const char* f, double v) {
        std::snprintf(buf, sizeof buf, f, v);
        return std::string(buf);
    };
    const Row rows[] = {
        {"Sim time", fmt("%.3f", world_.time)},
        {"FPS", fmt("%.0f", static_cast<double>(GetFPS()))},
        {"Physics steps/s", fmt("%.0f", stepsPerSec_)},
        {"Total energy E", fmt("%.6f", e)},
        {"Energy drift dE/E0", fmt("%.3e", rel)},
        {"Total momentum", fmt("%.3e", world_.momentum().norm())},
        {"Bodies", fmt("%.0f", static_cast<double>(world_.bodies.size()))},
    };
    for (const auto& row : rows) {
        text(row.label, x, y, kDim);
        textRight(row.value.c_str(), x + w, y, kText);
        y += 21;
    }
    y += 10;

    GuiLine({x, y, w, 12}, "Energy drift, log scale (last ~10 s)");
    y += 22;
    const float chartH = std::clamp(H - y - 64.0f, 80.0f, 230.0f);
    drawChart({x, y, w, chartH});
    y += chartH + 12;

    text("Space: play/pause    T/L: trails/labels", x, y, kDim);
    text("E0 is re-taken when a body is launched.", x, y + 20, kDim);
}

// ------------------------------------------------------------------ run ----

int App::run() {
    SetConfigFlags(FLAG_WINDOW_HIGHDPI | FLAG_MSAA_4X_HINT | FLAG_WINDOW_RESIZABLE);
    SetTraceLogLevel(LOG_WARNING);
    InitWindow(opt_.width, opt_.height, "N-body simulation (raylib)");
    if (!IsWindowReady()) {
        std::fprintf(stderr, "sim-gui: could not open a window\n");
        return 1;
    }
    SetWindowMinSize(960, 680);
    SetTargetFPS(60);
    SetExitKey(KEY_NULL);   // Esc should not quit by accident
    SimGuiLoadDarkStyle();
    GuiSetStyle(DEFAULT, TEXT_SIZE, 16);
    GuiSetStyle(DEFAULT, BACKGROUND_COLOR, ColorToInt(kPanelBg));
    fitView();

    const bool smoke = opt_.frames > 0;
    if (smoke) prewarm(8.0);   // fill trails so the screenshot shows orbits
    for (const auto& l : opt_.launches) launchBody({l[0], l[1]}, {l[2], l[3]});
    windowStart_ = GetTime();

    int rc = 0;
    long frame = 0;
    while (!WindowShouldClose()) {
        handleInput();
        if (playing_) advance(stepsFromLog(speedLog_));
        recordFrameStats();
        const double now = GetTime();
        if (now - windowStart_ >= 0.5) {
            stepsPerSec_ = static_cast<double>(stepsWindow_) / (now - windowStart_);
            stepsWindow_ = 0;
            windowStart_ = now;
        }

        ++frame;
        const bool last = smoke && frame >= opt_.frames;
        BeginDrawing();
        ClearBackground(kBackground);
        drawScene();
        drawOverlay();
        drawPanel();
        if (last && !opt_.screenshot.empty()) {
            // Read the back buffer before it is swapped. Unlike TakeScreenshot,
            // ExportImage uses the path verbatim (relative or absolute).
            rlDrawRenderBatchActive();
            Image img = LoadImageFromScreen();
            if (!ExportImage(img, opt_.screenshot.c_str())) {
                std::fprintf(stderr, "sim-gui: failed to write %s\n", opt_.screenshot.c_str());
                rc = 1;
            } else {
                std::printf("Screenshot written to %s (%dx%d)\n", opt_.screenshot.c_str(), img.width, img.height);
            }
            UnloadImage(img);
        }
        EndDrawing();
        if (last) break;
    }
    if (smoke)
        std::printf("Ran %ld frames: t = %.3f, bodies = %zu, |dE/E0| = %.3e\n", frame, world_.time,
                    world_.bodies.size(), std::fabs((world_.totalEnergy() - e0_) / e0_));
    CloseWindow();
    return rc;
}
