//! Vantheor Web Engine CSS implementation (Phase 1).
//!
//! The tokenizer and parser cover the authoring subset used by the minimal
//! rendering pipeline: selector lists, compound selectors, child/descendant
//! combinators, attribute selectors, declaration blocks and `!important`.
//! At-rules are skipped and counted; they are not applied yet.

pub mod parser;
pub mod tokenizer;

pub use parser::{
    AttributeSelector, Combinator, CompoundSelector, Declaration, Rule, Selector, Specificity,
    StyleSheet, ValueComponent, parse_declarations, parse_stylesheet,
};
pub use tokenizer::{Token, Tokenizer, tokenize};
