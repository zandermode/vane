//! Native shell integration for Vantheor Browser.
//!
//! This crate sits between the rendered [`vhe_paint::Canvas`] and the operating
//! system surface. It provides a damage-tracking software surface, an input
//! event model with Win32 message translation, and a framing layer on top of
//! Vantheor OS's real fixed-size IPC queues. The Win32 window backend is only
//! compiled on Windows; the rest is host-testable everywhere.

pub mod input;
pub mod ipc_bridge;
pub mod render_protocol;
pub mod surface;

#[cfg(windows)]
pub mod gpu;
#[cfg(windows)]
pub mod process;
#[cfg(windows)]
pub mod sandbox;
#[cfg(windows)]
pub mod window;

pub use input::{InputEvent, Key, Modifiers, MouseButton};
pub use ipc_bridge::{Assembler, BridgeError, MAX_FRAME_PAYLOAD, send_message};
pub use surface::{Damage, Surface};
