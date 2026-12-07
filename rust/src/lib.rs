//! N-body gravity simulation core shared by the `sim-demo` CLI and the `sim-gui` GUI,
//! plus the 3D world (`sim3d`), the Kronos battlefield (`arena`) and the game rules
//! (`combat`) of the `orbit-game` cockpit shooter "Orbit Hunter" and its synthesised
//! sound effects (`sfx`).

pub mod arena;
pub mod camera;
pub mod combat;
pub mod render;
pub mod sfx;
pub mod sim;
pub mod sim3d;
pub mod vec2;
pub mod vec3;
