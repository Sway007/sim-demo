use crate::sim::World;

/// Render the world into an ASCII frame (top-down view).
pub fn ascii_frame(w: &World, cols: usize, rows: usize, extent: f64) -> String {
    let mut grid = vec![vec![' '; cols]; rows];
    for b in &w.bodies {
        // Terminal cells are ~2x taller than wide, so scale x by 2.
        let cx = ((b.pos.x / extent) * 0.5 + 0.5) * cols as f64;
        let cy = ((-b.pos.y / extent) * 0.5 + 0.5) * rows as f64;
        if cx >= 0.0 && cy >= 0.0 && (cx as usize) < cols && (cy as usize) < rows {
            grid[cy as usize][cx as usize] = b.glyph;
        }
    }
    let border = format!("+{}+\n", "-".repeat(cols));
    let mut out = border.clone();
    for row in grid {
        out.push('|');
        out.extend(row);
        out.push_str("|\n");
    }
    out.push_str(&border);
    out
}
