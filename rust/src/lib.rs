//! N-body gravity simulation core shared by the `sim-demo` CLI and the `sim-gui` GUI
//! (`sim`, `sim3d`), plus the pure game logic of `ocean-aces` "怒海长空 Ocean Aces":
//! the lift-based flight model and mouse-aim assistant (`flight`), weapons, AI,
//! ships, waves and scoring (`battle`), the camera rig (`camera`), synthesised
//! sound effects (`sfx`) and procedural 3D models (`models`).

pub mod battle;
pub mod camera;
pub mod flight;
pub mod models;
pub mod render;
pub mod sfx;
pub mod sim;
pub mod sim3d;
pub mod vec2;
pub mod vec3;
