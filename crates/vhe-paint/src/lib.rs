//! Vantheor Web Engine paint pipeline and CPU raster backend (Phase 1).
//!
//! Converts a laid-out document into an ordered display list and rasterises it
//! into an RGB software framebuffer. There is no GPU or OS compositor wiring
//! yet; this backend is the deterministic host test target.

pub mod canvas;
pub mod commands;

pub use canvas::{Canvas, render};
pub use commands::{PaintCommand, build_paint_list};
