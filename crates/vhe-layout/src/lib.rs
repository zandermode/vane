//! Vantheor Web Engine layout engine (Phase 1).
//!
//! Block flow plus inline line breaking on top of the box model. Percentages
//! resolve against the containing block width; `em` uses the element font size.

pub mod geom;
pub mod incremental;
pub mod layout;

pub use geom::{EdgesPx, Rect};
pub use incremental::{IncrementalStats, outer_rect, relayout_dirty};
pub use layout::{
    Flow, FragmentKind, InlineFragment, Layout, LayoutBox, LayoutInput, LineBox, layout_document,
};
