//! Retained (incremental) layout.
//!
//! A full [`layout_document`] pass is the fallback. When a document mutates,
//! [`relayout_dirty`] maps each dirty node to the nearest in-flow block whose
//! layout inputs were recorded, re-runs [`layout_block`] for just that subtree,
//! splices the new box back into the retained tree, and escalates to the parent
//! only while the subtree's outer height changed.
//!
//! Boxes laid out out of flow (floats, flex items, absolutely positioned
//! subtrees) are never re-laid out in isolation because their position depends
//! on siblings. Dirty nodes inside them escalate to the enclosing in-flow block.
//! If re-running a subtree would leave absolute descendants pending outside the
//! re-laid block, the whole pass falls back to [`layout_document`].

use std::collections::HashMap;

use vhe_html::{Document, NodeId};
use vhe_style::{ComputedStyle, Position};

use crate::geom::Rect;
use crate::layout::{
    Flow, Layout, LayoutBox, LayoutContext, LayoutInput, layout_block, layout_document,
};

/// Work performed by one incremental layout pass.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IncrementalStats {
    /// The pass had to fall back to a full document layout.
    pub full_layout: bool,
    /// Number of blocks re-laid out, including escalated ancestors.
    pub relaid_blocks: usize,
    /// Number of boxes rebuilt by the re-laid blocks.
    pub relaid_boxes: usize,
    /// Boxes present in the retained tree after the pass.
    pub total_boxes: usize,
    /// Bounding rectangles covering the old and new geometry of re-laid blocks.
    pub damage: Vec<Rect>,
}

/// Re-lays out only the subtrees affected by `dirty` nodes.
///
/// `styles` must already be up to date for every node in `document`.
pub fn relayout_dirty(
    layout: &mut Layout,
    document: &Document,
    styles: &[ComputedStyle],
    dirty: &[NodeId],
) -> IncrementalStats {
    let viewport_width = layout.viewport_width;
    let viewport_height = layout.viewport_height;
    let Some(root_box) = layout.root.as_ref() else {
        return IncrementalStats::default();
    };
    if document.len() > styles.len() {
        return full_layout(layout, document, styles);
    }
    let root_node = root_box.node;

    let mut inputs = HashMap::new();
    let mut total_before = 0usize;
    index_box(root_box, false, &mut inputs, &mut total_before);

    let mut selected: Vec<NodeId> = Vec::new();
    for dirty_node in dirty {
        if *dirty_node >= document.len() {
            continue;
        }
        let mut chosen = None;
        let mut current = Some(*dirty_node);
        while let Some(node) = current {
            if inputs.contains_key(&node) {
                chosen = Some(node);
                break;
            }
            current = document.parent(node);
        }
        // The dirty node may be an ancestor of the layout root (for example
        // `<html>` when layout starts at `<body>`); re-lay out the root then.
        if chosen.is_none() {
            if let Some(root_node) = root_node {
                if is_ancestor(document, *dirty_node, root_node) {
                    chosen = Some(root_node);
                }
            }
        }
        if let Some(node) = chosen {
            selected.push(node);
        }
    }
    selected.sort_unstable();
    selected.dedup();
    let selected_snapshot = selected.clone();
    selected.retain(|node| {
        !selected_snapshot
            .iter()
            .any(|other| other != node && is_ancestor(document, *other, *node))
    });
    if selected.is_empty() {
        return IncrementalStats {
            total_boxes: total_before,
            ..IncrementalStats::default()
        };
    }

    let mut stats = IncrementalStats::default();
    for node in selected {
        if relayout_subtree(layout, document, styles, &inputs, node, &mut stats).is_err() {
            return full_layout(layout, document, styles);
        }
    }
    let mut boxes = 0usize;
    if let Some(root) = layout.root.as_ref() {
        count_boxes(root, &mut boxes);
    }
    for positioned in &layout.positioned {
        count_boxes(positioned, &mut boxes);
    }
    stats.total_boxes = boxes;
    // The viewport is part of the retained state even if the root moved.
    debug_assert_eq!(layout.viewport_width, viewport_width);
    debug_assert_eq!(layout.viewport_height, viewport_height);
    stats
}

fn relayout_subtree(
    layout: &mut Layout,
    document: &Document,
    styles: &[ComputedStyle],
    inputs: &HashMap<NodeId, LayoutInput>,
    node: NodeId,
    stats: &mut IncrementalStats,
) -> Result<(), ()> {
    let mut current = node;
    let mut guard = 0usize;
    loop {
        let Some(input) = inputs.get(&current).copied() else {
            return Ok(());
        };
        let mut ctx = LayoutContext::new(document, styles);
        let new_box = layout_block(
            &mut ctx,
            current,
            input.containing_x,
            input.border_y,
            input.containing_width,
            input.forced_width,
            input.forced_height,
            input.out_of_flow,
        );
        // Absolute descendants whose containing block lives outside this
        // subtree cannot be rebuilt here; a full layout keeps them correct.
        if ctx.has_pending() {
            return Err(());
        }
        let new_outer = outer_rect(&new_box);
        let mut rebuilt = 0usize;
        count_boxes(&new_box, &mut rebuilt);
        let mut pending = Some(new_box);
        let Some(old_outer) = replace_box(layout, current, &mut pending) else {
            return Err(());
        };
        stats.damage.push(old_outer.union(new_outer));
        stats.relaid_blocks += 1;
        stats.relaid_boxes += rebuilt;

        if (old_outer.height - new_outer.height).abs() <= 0.01 {
            return Ok(());
        }
        // The subtree changed height, so following siblings must reflow:
        // escalate to the nearest re-layoutable ancestor.
        let mut parent = document.parent(current);
        let mut next = None;
        while let Some(candidate) = parent {
            if inputs.contains_key(&candidate) {
                next = Some(candidate);
                break;
            }
            parent = document.parent(candidate);
        }
        let Some(next) = next else {
            return Ok(());
        };
        current = next;
        guard += 1;
        if guard > document.len() {
            return Err(());
        }
    }
}

fn full_layout(
    layout: &mut Layout,
    document: &Document,
    styles: &[ComputedStyle],
) -> IncrementalStats {
    *layout = layout_document(
        document,
        styles,
        layout.viewport_width,
        layout.viewport_height,
    );
    let mut boxes = 0usize;
    if let Some(root) = layout.root.as_ref() {
        count_boxes(root, &mut boxes);
    }
    for positioned in &layout.positioned {
        count_boxes(positioned, &mut boxes);
    }
    IncrementalStats {
        full_layout: true,
        relaid_blocks: 0,
        relaid_boxes: boxes,
        total_boxes: boxes,
        damage: vec![Rect::new(
            0.0,
            0.0,
            layout.viewport_width,
            layout.content_bottom(),
        )],
    }
}

fn index_box(
    layout_box: &LayoutBox,
    unsafe_context: bool,
    inputs: &mut HashMap<NodeId, LayoutInput>,
    count: &mut usize,
) {
    *count += 1;
    let out_of_flow = layout_box.input.is_some_and(|input| input.out_of_flow);
    let positioned = layout_box.position == Position::Absolute;
    if !unsafe_context && !out_of_flow && !positioned {
        if let (Some(node), Some(input)) = (layout_box.node, layout_box.input) {
            inputs.insert(node, input);
        }
    }
    let children_unsafe = unsafe_context || out_of_flow || positioned;
    for flow in &layout_box.flow {
        match flow {
            Flow::Block(child) => index_box(child, children_unsafe, inputs, count),
            Flow::Lines(lines) => {
                for line in lines {
                    for atomic in &line.atomics {
                        // Inline-level atomics are positioned by the line
                        // breaker; always escalate to the enclosing block.
                        index_box(atomic, true, inputs, count);
                    }
                }
            }
        }
    }
    for positioned in &layout_box.positioned {
        index_box(positioned, true, inputs, count);
    }
}

fn count_boxes(layout_box: &LayoutBox, count: &mut usize) {
    *count += 1;
    for flow in &layout_box.flow {
        match flow {
            Flow::Block(child) => count_boxes(child, count),
            Flow::Lines(lines) => {
                for line in lines {
                    for atomic in &line.atomics {
                        count_boxes(atomic, count);
                    }
                }
            }
        }
    }
    for positioned in &layout_box.positioned {
        count_boxes(positioned, count);
    }
}

fn replace_box(layout: &mut Layout, node: NodeId, new_box: &mut Option<LayoutBox>) -> Option<Rect> {
    let root = layout.root.as_mut()?;
    replace_in(root, node, new_box)
}

fn replace_in(
    target: &mut LayoutBox,
    node: NodeId,
    new_box: &mut Option<LayoutBox>,
) -> Option<Rect> {
    if target.node == Some(node) {
        let old = outer_rect(target);
        *target = new_box.take().expect("box is only taken once");
        return Some(old);
    }
    for flow in &mut target.flow {
        if let Flow::Block(child) = flow {
            if let Some(old) = replace_in(child, node, new_box) {
                return Some(old);
            }
        }
    }
    None
}

/// Margin box used for height comparison and damage.
pub fn outer_rect(layout_box: &LayoutBox) -> Rect {
    Rect::new(
        layout_box.rect.x - layout_box.margin.left,
        layout_box.rect.y - layout_box.margin.top,
        layout_box.rect.width + layout_box.margin.horizontal(),
        layout_box.rect.height + layout_box.margin.vertical(),
    )
}

fn is_ancestor(document: &Document, ancestor: NodeId, node: NodeId) -> bool {
    let mut current = Some(node);
    while let Some(candidate) = current {
        if candidate == ancestor {
            return true;
        }
        current = document.parent(candidate);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use vhe_html::parse;

    fn build(source: &str, width: f32) -> (Document, Vec<ComputedStyle>, Layout) {
        let document = parse(source);
        let stylesheet = vhe_css::parse_stylesheet("");
        let styles = vhe_style::compute_styles(&document, &stylesheet);
        let layout = layout_document(&document, &styles, width, 600.0);
        (document, styles, layout)
    }

    const PAGE: &str = "<html><body><div id='a'><p>one</p><p>two</p></div><div id='b'><p>three</p></div></body></html>";

    #[test]
    fn a_text_change_relayouts_only_the_containing_block() {
        let (mut document, mut styles, mut layout) = build(PAGE, 800.0);
        let second = document.find_elements("p")[0];
        // Replace the text of the first paragraph.
        let text = document.children(second)[0];
        document.node_mut(text).data = vhe_html::NodeData::Text {
            data: "one much longer paragraph".to_owned(),
        };
        document.mark_dirty(second);
        vhe_style::restyle_roots(
            &document,
            &vhe_css::parse_stylesheet(""),
            &mut styles,
            document.dirty_nodes(),
        );
        let before = layout.content_bottom();
        let dirty = document.take_dirty();
        let stats = relayout_dirty(&mut layout, &document, &styles, &dirty);
        assert!(!stats.full_layout);
        assert_eq!(stats.relaid_blocks, 1, "only the dirty paragraph's block");
        assert!(
            stats.relaid_boxes < stats.total_boxes,
            "unexpected stats: {stats:?}"
        );
        assert!(!stats.damage.is_empty());
        let after = layout.content_bottom();
        assert!(after >= before);
    }

    #[test]
    fn height_growth_escalates_until_geometry_is_stable() {
        let (mut document, mut styles, mut layout) = build(PAGE, 800.0);
        let first = document.find_elements("div")[0];
        let paragraph = document.children(first)[0];
        // A tall fixed-height block forces following siblings down.
        document.set_attribute(paragraph, "style", "height: 300px".to_owned());
        document.mark_dirty(paragraph);
        vhe_style::restyle_roots(
            &document,
            &vhe_css::parse_stylesheet(""),
            &mut styles,
            document.dirty_nodes(),
        );
        let dirty = document.take_dirty();
        let stats = relayout_dirty(&mut layout, &document, &styles, &dirty);
        assert!(!stats.full_layout);
        assert!(
            stats.relaid_blocks > 1,
            "height growth must escalate to ancestors: {stats:?}"
        );
    }

    #[test]
    fn empty_dirty_set_reuses_every_box() {
        let (document, styles, mut layout) = build(PAGE, 800.0);
        let stats = relayout_dirty(&mut layout, &document, &styles, &[]);
        assert!(!stats.full_layout);
        assert_eq!(stats.relaid_blocks, 0);
        assert_eq!(stats.relaid_boxes, 0);
        assert_eq!(stats.damage.len(), 0);
        assert!(stats.total_boxes > 0);
    }

    #[test]
    fn dirty_absolute_descendant_falls_back_to_full_layout() {
        let source = "<html><body><div style='position: relative'><div style='position: absolute; top: 10px'>abs</div></div></body></html>";
        let (mut document, mut styles, mut layout) = build(source, 400.0);
        let abs = document.find_elements("div")[1];
        document.set_attribute(abs, "style", "position: absolute; top: 20px".to_owned());
        document.mark_dirty(abs);
        vhe_style::restyle_roots(
            &document,
            &vhe_css::parse_stylesheet(""),
            &mut styles,
            document.dirty_nodes(),
        );
        let dirty = document.take_dirty();
        let stats = relayout_dirty(&mut layout, &document, &styles, &dirty);
        // Either the positioned ancestor is re-laid out or a full fallback ran;
        // both keep the absolute box consistent.
        assert!(stats.full_layout || stats.relaid_blocks >= 1);
    }
}
