#include "render.hpp"
#include <vector>

std::string asciiFrame(const World& w, int cols, int rows, double extent) {
    std::vector<std::string> grid(rows, std::string(cols, ' '));
    for (const auto& b : w.bodies) {
        const double cx = ((b.pos.x / extent) * 0.5 + 0.5) * cols;
        const double cy = ((-b.pos.y / extent) * 0.5 + 0.5) * rows;
        if (cx >= 0 && cy >= 0 && cx < cols && cy < rows)
            grid[static_cast<int>(cy)][static_cast<int>(cx)] = b.glyph;
    }
    const std::string border = "+" + std::string(cols, '-') + "+\n";
    std::string out = border;
    for (const auto& row : grid) out += "|" + row + "|\n";
    return out + border;
}
