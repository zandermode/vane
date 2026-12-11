//! Vantheor Web Engine style engine (Phase 1).
//!
//! Selector matching, cascading and computed value construction. The
//! user-agent stylesheet is authored in the same CSS subset as page styles.

pub mod cascade;
pub mod values;

pub use cascade::{
    USER_AGENT_CSS, compute_styles, compute_styles_with, matches_selector, parse_color,
    parse_length, restyle_roots, restyle_subtree, restyle_subtree_with, user_agent_stylesheet,
};
pub use values::{
    AlignItems, BorderStyle, Color, ComputedStyle, Display, Edges, FlexDirection, Float,
    JustifyContent, Length, Position, TextAlign, Transform2D, WhiteSpace,
};
