//! Vantheor browser kernel.
//!
//! The platform-independent core of the browser: retained render sessions, tab
//! lifecycle with navigation history, and conversion of rasterised output into
//! the Vantheor OS compositor frame protocol. A host (desktop process or an OS
//! user-space app) drives the kernel with plain Rust calls and consumes frames
//! through [`FrameSink`].
//!
//! The crate has no dependency on a windowing toolkit, so it also builds where
//! only `core`/`alloc`-style services are available; frame fragments are capped
//! at the OS IPC message size and use the same `VHR1`/`VHC1`/`VHE1` layout.

pub mod frame;
pub mod kernel;
pub mod session;

pub use frame::{Frame, FrameError, FrameSink, encode_frame};
pub use kernel::{BrowserKernel, Tab, TabId};
pub use session::{RefreshStats, RenderSession};

/// Largest viewport edge accepted by the renderer and the OS compositor.
pub const MAX_VIEWPORT_DIMENSION: u32 = 16_384;

/// Hard cap on rasterised pixels (width × height) per frame.
pub const MAX_CANVAS_PIXELS: u64 = 32 * 1024 * 1024;
