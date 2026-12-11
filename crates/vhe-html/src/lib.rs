//! Vantheor Web Engine HTML implementation (Phase 1).
//!
//! This crate intentionally exposes its current limits: the tokenizer and tree
//! builder cover common authoring constructs, not the complete HTML5 parsing
//! algorithm. See `COMPATIBILITY.md` in the repository root.

pub mod dom;
pub mod parser;
pub mod tokenizer;

pub use dom::{Attribute, Document, Node, NodeData, NodeId};
pub use parser::parse;
pub use tokenizer::{Token, Tokenizer};
