//! Phase 2 layout: block flow with inline line boxes, vertical margin
//! collapsing, floats and relative/absolute positioning.
//!
//! Tables, flex/grid and float escape across block boundaries are not
//! implemented. Every block establishes its own float context, so a float only
//! affects the line boxes of its own block and that block's descendants.

use vhe_html::{Document, NodeData, NodeId};
use vhe_style::{
    AlignItems, BorderStyle, Color, ComputedStyle, Display, Edges, FlexDirection, Float,
    JustifyContent, Length, Position, TextAlign, Transform2D, WhiteSpace,
};
use vhe_text::FontMetrics;

use crate::geom::{EdgesPx, Rect};

#[derive(Clone, Debug)]
pub struct Layout {
    pub viewport_width: f32,
    pub viewport_height: f32,
    pub root: Option<LayoutBox>,
    /// Absolutely positioned boxes whose containing block is the initial
    /// containing block (no positioned ancestor).
    pub positioned: Vec<LayoutBox>,
}

impl Layout {
    /// Bottom edge of all laid-out content, used to grow the paint surface.
    pub fn content_bottom(&self) -> f32 {
        let mut bottom: f32 = 0.0;
        if let Some(root) = &self.root {
            bottom = bottom.max(max_bottom(root));
        }
        for item in &self.positioned {
            bottom = bottom.max(max_bottom(item));
        }
        bottom
    }
}

fn max_bottom(layout_box: &LayoutBox) -> f32 {
    let mut bottom = layout_box.rect.bottom();
    for flow in &layout_box.flow {
        if let Flow::Block(child) = flow {
            bottom = bottom.max(max_bottom(child));
        }
    }
    for positioned in &layout_box.positioned {
        bottom = bottom.max(max_bottom(positioned));
    }
    bottom
}

/// The arguments a box was laid out with. Stored so the retained layout can
/// re-run one subtree without laying out the whole document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutInput {
    pub containing_x: f32,
    pub border_y: f32,
    pub containing_width: f32,
    pub forced_width: Option<f32>,
    pub forced_height: Option<f32>,
    pub out_of_flow: bool,
}

#[derive(Clone, Debug)]
pub struct LayoutBox {
    pub node: Option<NodeId>,
    pub tag: Option<String>,
    pub rect: Rect,
    /// Re-layout inputs, absent for boxes built without the block algorithm.
    pub input: Option<LayoutInput>,
    pub margin: EdgesPx,
    pub padding: EdgesPx,
    pub border: EdgesPx,
    pub border_style: Edges<BorderStyle>,
    pub background_color: Color,
    pub border_color: Color,
    pub position: Position,
    /// Inherited `opacity` product for painting.
    pub opacity: f32,
    /// Inherited minimal transform for painting.
    pub transform: Transform2D,
    pub flow: Vec<Flow>,
    /// Absolutely positioned descendants, painted after `flow`.
    pub positioned: Vec<LayoutBox>,
}

#[derive(Clone, Debug)]
pub enum Flow {
    Block(Box<LayoutBox>),
    Lines(Vec<LineBox>),
}

#[derive(Clone, Debug)]
pub struct LineBox {
    pub rect: Rect,
    pub baseline: f32,
    pub fragments: Vec<InlineFragment>,
    pub decorations: Vec<InlineFragment>,
    /// Atomic inline-level boxes (inline-block) laid out on this line. They
    /// paint after the line's decorations and fragments.
    pub atomics: Vec<LayoutBox>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FragmentKind {
    Text { text: String, bold: bool },
    Image,
    Decoration,
}

#[derive(Clone, Debug)]
pub struct InlineFragment {
    pub node: NodeId,
    pub rect: Rect,
    pub kind: FragmentKind,
    pub color: Color,
    pub font_size: f32,
    pub underline: bool,
    pub background_color: Color,
    pub border: EdgesPx,
    pub border_style: Edges<BorderStyle>,
    pub border_color: Color,
}

/// Containing block for absolutely positioned boxes: the padding box of the
/// nearest positioned ancestor, or the initial containing block.
#[derive(Clone, Copy, Debug)]
struct ContainingBlock {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

#[derive(Clone, Debug)]
struct PendingAbsolute {
    node: NodeId,
    static_x: f32,
    static_y: f32,
}

#[derive(Clone, Copy, Debug)]
struct FloatItem {
    rect: Rect,
    left: bool,
}

pub(crate) struct LayoutContext<'a> {
    pub(crate) document: &'a Document,
    pub(crate) styles: &'a [ComputedStyle],
    pending: Vec<PendingAbsolute>,
    floats: Vec<FloatItem>,
}

impl<'a> LayoutContext<'a> {
    pub(crate) fn new(document: &'a Document, styles: &'a [ComputedStyle]) -> Self {
        Self {
            document,
            styles,
            pending: Vec::new(),
            floats: Vec::new(),
        }
    }

    /// Whether absolute descendants were left for an outer containing block.
    pub(crate) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }
}

pub fn layout_document(
    document: &Document,
    styles: &[ComputedStyle],
    viewport_width: f32,
    viewport_height: f32,
) -> Layout {
    let root_node = document
        .find_elements("body")
        .first()
        .copied()
        .or_else(|| document.element_children(document.root()).first().copied());
    let Some(node) = root_node else {
        return Layout {
            viewport_width,
            viewport_height,
            root: None,
            positioned: Vec::new(),
        };
    };
    if styles[node].display == Display::None {
        return Layout {
            viewport_width,
            viewport_height,
            root: None,
            positioned: Vec::new(),
        };
    }
    let mut ctx = LayoutContext {
        document,
        styles,
        pending: Vec::new(),
        floats: Vec::new(),
    };
    // The root's top margin collapses with its first in-flow block child, so
    // the body border box starts at the collapsed margin offset.
    let border_y = collapsed_margin_top(document, styles, node);
    let root = layout_root(&mut ctx, node, viewport_width, border_y);

    let initial = ContainingBlock {
        x: 0.0,
        y: 0.0,
        width: viewport_width,
        height: viewport_height,
    };
    let pending = std::mem::take(&mut ctx.pending);
    let mut positioned = Vec::new();
    for item in pending {
        positioned.push(layout_absolute(&mut ctx, &item, &initial));
    }

    Layout {
        viewport_width,
        viewport_height,
        root: Some(root),
        positioned,
    }
}

fn layout_root(
    ctx: &mut LayoutContext,
    node: NodeId,
    viewport_width: f32,
    border_y: f32,
) -> LayoutBox {
    layout_block(ctx, node, 0.0, border_y, viewport_width, None, None, false)
}

/// Used border widths as layout geometry. Sides whose `border-style` is
/// `none`/`hidden` are zero.
fn used_border(style: &ComputedStyle) -> EdgesPx {
    let border = style.border_px();
    EdgesPx {
        top: border.top,
        right: border.right,
        bottom: border.bottom,
        left: border.left,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_block(
    ctx: &mut LayoutContext,
    node: NodeId,
    containing_x: f32,
    border_y: f32,
    containing_width: f32,
    forced_width: Option<f32>,
    forced_height: Option<f32>,
    out_of_flow: bool,
) -> LayoutBox {
    let document = ctx.document;
    let styles = ctx.styles;
    let input = LayoutInput {
        containing_x,
        border_y,
        containing_width,
        forced_width,
        forced_height,
        out_of_flow,
    };
    let float_base = ctx.floats.len();
    let style = &styles[node];
    let border = used_border(style);
    let padding = EdgesPx {
        top: style.padding.top.resolve(containing_width, style.font_size),
        right: style
            .padding
            .right
            .resolve(containing_width, style.font_size),
        bottom: style
            .padding
            .bottom
            .resolve(containing_width, style.font_size),
        left: style
            .padding
            .left
            .resolve(containing_width, style.font_size),
    };
    let mut margin = EdgesPx {
        top: style.margin.top.resolve(containing_width, style.font_size),
        right: style
            .margin
            .right
            .resolve(containing_width, style.font_size),
        bottom: style
            .margin
            .bottom
            .resolve(containing_width, style.font_size),
        left: style.margin.left.resolve(containing_width, style.font_size),
    };

    let explicit_width = if let Some(forced) = forced_width {
        Some(forced.max(0.0))
    } else if style.width.is_auto() {
        None
    } else {
        Some(
            style
                .width
                .resolve(containing_width, style.font_size)
                .max(0.0),
        )
    };
    let content_width = if let Some(width) = explicit_width {
        if forced_width.is_none() {
            let available =
                (containing_width - width - border.horizontal() - padding.horizontal()).max(0.0);
            let left_auto = style.margin.left.is_auto();
            let right_auto = style.margin.right.is_auto();
            match (left_auto, right_auto) {
                (true, true) => {
                    margin.left = available / 2.0;
                    margin.right = available / 2.0;
                }
                (true, false) => margin.left = (available - margin.right).max(0.0),
                (false, true) => margin.right = (available - margin.left).max(0.0),
                (false, false) => {}
            }
        } else {
            // Out-of-flow boxes resolve `auto` margins to zero.
            if style.margin.left.is_auto() {
                margin.left = 0.0;
            }
            if style.margin.right.is_auto() {
                margin.right = 0.0;
            }
        }
        width
    } else {
        (containing_width - margin.horizontal() - border.horizontal() - padding.horizontal())
            .max(0.0)
    };

    let border_x = containing_x + margin.left;
    let content_x = border_x + border.left + padding.left;
    let content_y = border_y + border.top + padding.top;

    let mut flow = Vec::new();
    let mut positioned_children: Vec<LayoutBox> = Vec::new();
    let mut cursor_y = content_y;
    let pending_start = ctx.pending.len();
    let definite_height = if style.height.is_auto() {
        None
    } else {
        Some(
            style
                .height
                .resolve(containing_width, style.font_size)
                .max(0.0),
        )
    };

    match style.display {
        Display::Flex => {
            let used_height = layout_flex_children(
                ctx,
                node,
                content_x,
                content_y,
                content_width,
                definite_height,
                &mut flow,
            );
            cursor_y = content_y + used_height;
        }
        Display::Table => {
            let used_height =
                layout_table_children(ctx, node, content_x, content_y, content_width, &mut flow);
            cursor_y = content_y + used_height;
        }
        Display::TableRow => {
            let used_height = layout_table_row(
                ctx,
                node,
                content_x,
                content_y,
                content_width,
                None,
                &mut flow,
            );
            cursor_y = content_y + used_height;
        }
        _ => {
            let mut pending_bottom_margin = 0.0f32;
            let mut inline_run: Vec<NodeId> = Vec::new();
            let mut laid_out_any = false;
            let collapses_top = !out_of_flow && border.top == 0.0 && padding.top == 0.0;

            for child in document.children(node) {
                let child_style = &styles[*child];
                if !child_style.display.is_block_level() {
                    if child_style.display != Display::None {
                        inline_run.push(*child);
                    }
                    continue;
                }
                if child_style.position == Position::Absolute {
                    ctx.pending.push(PendingAbsolute {
                        node: *child,
                        static_x: content_x,
                        static_y: cursor_y,
                    });
                    continue;
                }

                // Flush any inline content that precedes this block child.
                if !inline_run.is_empty() {
                    let start = cursor_y + pending_bottom_margin;
                    let (lines, height) = layout_inline(
                        ctx,
                        &inline_run,
                        content_x,
                        start,
                        content_width,
                        style.text_align,
                    );
                    if !lines.is_empty() {
                        flow.push(Flow::Lines(lines));
                        cursor_y = start + height;
                        pending_bottom_margin = 0.0;
                        laid_out_any = true;
                    }
                    inline_run.clear();
                }

                if child_style.float != Float::None {
                    let float_box = layout_float(
                        ctx,
                        *child,
                        content_x,
                        cursor_y,
                        content_width,
                        child_style.float,
                    );
                    ctx.floats.push(FloatItem {
                        rect: float_box.rect,
                        left: child_style.float == Float::Left,
                    });
                    flow.push(Flow::Block(Box::new(float_box)));
                    continue;
                }

                let child_top = collapsed_margin_top(document, styles, *child);
                let offset = if !laid_out_any && collapses_top {
                    0.0
                } else {
                    collapse_margins(pending_bottom_margin, child_top)
                };
                let child_box = layout_block(
                    ctx,
                    *child,
                    content_x,
                    cursor_y + offset,
                    content_width,
                    None,
                    None,
                    false,
                );
                cursor_y = child_box.rect.bottom();
                pending_bottom_margin = collapsed_margin_bottom(document, styles, *child);
                flow.push(Flow::Block(Box::new(child_box)));
                laid_out_any = true;
            }

            if !inline_run.is_empty() {
                let start = cursor_y + pending_bottom_margin;
                let (lines, height) = layout_inline(
                    ctx,
                    &inline_run,
                    content_x,
                    start,
                    content_width,
                    style.text_align,
                );
                if !lines.is_empty() {
                    flow.push(Flow::Lines(lines));
                    cursor_y = start + height;
                    pending_bottom_margin = 0.0;
                }
            }

            // A bottom border or padding stops the last child's bottom margin
            // from collapsing out of this box.
            if border.bottom > 0.0 || padding.bottom > 0.0 {
                cursor_y += pending_bottom_margin;
            }
        }
    }

    let content_height = (cursor_y - content_y).max(0.0);
    let height = if let Some(forced) = forced_height {
        forced.max(0.0)
    } else if style.height.is_auto() {
        content_height
    } else {
        style
            .height
            .resolve(containing_width, style.font_size)
            .max(0.0)
    };
    let mut result = LayoutBox {
        node: Some(node),
        tag: document.tag_name(node).map(str::to_owned),
        input: Some(input),
        rect: Rect::new(
            border_x,
            border_y,
            content_width + padding.horizontal() + border.horizontal(),
            height + padding.vertical() + border.vertical(),
        ),
        margin,
        padding,
        border,
        border_style: style.border_style,
        background_color: style.background_color,
        border_color: style.border_color,
        position: style.position,
        opacity: style.opacity,
        transform: style.transform,
        flow,
        positioned: Vec::new(),
    };

    // Absolutely positioned descendants belong to the nearest positioned
    // ancestor (or the initial containing block when none exists).
    if style.position != Position::Static {
        let pending: Vec<PendingAbsolute> = ctx.pending.drain(pending_start..).collect();
        if !pending.is_empty() {
            let containing = ContainingBlock {
                x: result.rect.x + result.border.left,
                y: result.rect.y + result.border.top,
                width: (result.rect.width - result.border.horizontal()).max(0.0),
                height: (result.rect.height - result.border.vertical()).max(0.0),
            };
            for item in pending {
                let absolute = layout_absolute(ctx, &item, &containing);
                positioned_children.push(absolute);
            }
        }
    }
    result.positioned = positioned_children;

    if style.position == Position::Relative {
        let dx = relative_offset(
            style.inset.left,
            style.inset.right,
            containing_width,
            style.font_size,
        );
        let dy = relative_offset(
            style.inset.top,
            style.inset.bottom,
            containing_width,
            style.font_size,
        );
        if dx != 0.0 || dy != 0.0 {
            translate_box(&mut result, dx, dy);
        }
    }

    ctx.floats.truncate(float_base);
    result
}

/// Resolves margin, padding and used border edges against a containing width.
fn box_edges(style: &ComputedStyle, containing_width: f32) -> (EdgesPx, EdgesPx, EdgesPx) {
    let font_size = style.font_size;
    let margin = EdgesPx {
        top: style.margin.top.resolve(containing_width, font_size),
        right: style.margin.right.resolve(containing_width, font_size),
        bottom: style.margin.bottom.resolve(containing_width, font_size),
        left: style.margin.left.resolve(containing_width, font_size),
    };
    let padding = EdgesPx {
        top: style.padding.top.resolve(containing_width, font_size),
        right: style.padding.right.resolve(containing_width, font_size),
        bottom: style.padding.bottom.resolve(containing_width, font_size),
        left: style.padding.left.resolve(containing_width, font_size),
    };
    (margin, padding, used_border(style))
}

/// Builds a box for a node without running its content layout. Used for table
/// row wrappers, whose cells are laid out separately.
fn styled_container_box(
    document: &Document,
    styles: &[ComputedStyle],
    node: NodeId,
    rect: Rect,
    flow: Vec<Flow>,
) -> LayoutBox {
    let style = &styles[node];
    let (margin, padding, border) = box_edges(style, rect.width.max(1.0));
    LayoutBox {
        node: Some(node),
        tag: document.tag_name(node).map(str::to_owned),
        input: None,
        rect,
        margin,
        padding,
        border,
        border_style: style.border_style,
        background_color: style.background_color,
        border_color: style.border_color,
        position: Position::Static,
        opacity: style.opacity,
        transform: style.transform,
        flow,
        positioned: Vec::new(),
    }
}

/// Laid-out flex item bookkeeping.
struct FlexItem {
    node: NodeId,
    prefix_main: f32,
    base_main: f32,
    grow: f32,
    shrink: f32,
}

/// Lays out the children of a flex container and appends their boxes to
/// `flow`. Returns the used content height. Only single-line row/column flex is
/// implemented; wrapping, reverse ordering and `align-content` are absent.
fn layout_flex_children(
    ctx: &mut LayoutContext,
    node: NodeId,
    content_x: f32,
    content_y: f32,
    content_width: f32,
    definite_height: Option<f32>,
    flow: &mut Vec<Flow>,
) -> f32 {
    let document = ctx.document;
    let styles = ctx.styles;
    let container = &styles[node];
    let direction = container.flex_direction;
    let justify = container.justify_content;
    let align = container.align_items;

    let mut item_nodes: Vec<NodeId> = Vec::new();
    for child in document.children(node) {
        let style = &styles[*child];
        if style.display == Display::None {
            continue;
        }
        if !matches!(document.node(*child).data, NodeData::Element { .. }) {
            continue;
        }
        if style.position == Position::Absolute {
            ctx.pending.push(PendingAbsolute {
                node: *child,
                static_x: content_x,
                static_y: content_y,
            });
            continue;
        }
        item_nodes.push(*child);
    }
    if item_nodes.is_empty() {
        return 0.0;
    }

    let mut items: Vec<FlexItem> = Vec::new();
    for item in &item_nodes {
        let style = &styles[*item];
        let (margin, padding, border) = box_edges(style, content_width);
        match direction {
            FlexDirection::Row => {
                let prefix_main = margin.horizontal() + padding.horizontal() + border.horizontal();
                let available = (content_width - prefix_main).max(0.0);
                let basis = if !style.flex_basis.is_auto() {
                    style.flex_basis.resolve(content_width, style.font_size)
                } else if !style.width.is_auto() {
                    style.width.resolve(content_width, style.font_size)
                } else {
                    intrinsic_content_width(document, styles, *item, available).min(available)
                };
                items.push(FlexItem {
                    node: *item,
                    prefix_main,
                    base_main: basis.max(0.0),
                    grow: style.flex_grow,
                    shrink: style.flex_shrink,
                });
            }
            FlexDirection::Column => {
                let prefix_main = margin.vertical() + padding.vertical() + border.vertical();
                let width_option = if style.width.is_auto() {
                    None
                } else {
                    Some(style.width.resolve(content_width, style.font_size).max(0.0))
                };
                // Trial layout to obtain the natural content height.
                let mut sub = LayoutContext {
                    document,
                    styles,
                    pending: Vec::new(),
                    floats: Vec::new(),
                };
                let trial = layout_block(
                    &mut sub,
                    *item,
                    0.0,
                    0.0,
                    content_width,
                    width_option,
                    None,
                    true,
                );
                let natural = (trial.rect.height - border.vertical() - padding.vertical()).max(0.0);
                let basis = if !style.flex_basis.is_auto() {
                    style.flex_basis.resolve(content_width, style.font_size)
                } else if !style.height.is_auto() {
                    style.height.resolve(content_width, style.font_size)
                } else {
                    natural
                };
                items.push(FlexItem {
                    node: *item,
                    prefix_main,
                    base_main: basis.max(0.0),
                    grow: style.flex_grow,
                    shrink: style.flex_shrink,
                });
            }
        }
    }

    let total_outer: f32 = items
        .iter()
        .map(|item| item.prefix_main + item.base_main)
        .sum();
    let main_size = match direction {
        FlexDirection::Row => content_width,
        FlexDirection::Column => definite_height.unwrap_or(total_outer),
    };
    let free = main_size - total_outer;
    let mut targets: Vec<f32> = items.iter().map(|item| item.base_main).collect();
    if free > 0.0 {
        let grow_sum: f32 = items.iter().map(|item| item.grow).sum();
        if grow_sum > 0.0 {
            for (index, item) in items.iter().enumerate() {
                targets[index] += free * item.grow / grow_sum;
            }
        }
    } else if free < 0.0 {
        let weight_sum: f32 = items
            .iter()
            .map(|item| item.shrink * (item.prefix_main + item.base_main))
            .sum();
        if weight_sum > 0.0 {
            for (index, item) in items.iter().enumerate() {
                let weight = item.shrink * (item.prefix_main + item.base_main);
                targets[index] = (targets[index] + free * weight / weight_sum).max(0.0);
            }
        }
    }

    let used_outer: f32 = items
        .iter()
        .enumerate()
        .map(|(index, item)| item.prefix_main + targets[index])
        .sum();
    let leftover = (main_size - used_outer).max(0.0);
    let item_count = items.len() as f32;
    let (start_offset, gap) = match justify {
        JustifyContent::FlexStart => (0.0, 0.0),
        JustifyContent::Center => (leftover / 2.0, 0.0),
        JustifyContent::FlexEnd => (leftover, 0.0),
        JustifyContent::SpaceBetween => {
            if items.len() > 1 {
                (0.0, leftover / (item_count - 1.0))
            } else {
                (0.0, 0.0)
            }
        }
        JustifyContent::SpaceAround => {
            let gap = leftover / item_count;
            (gap / 2.0, gap)
        }
    };

    match direction {
        FlexDirection::Row => {
            let mut boxes: Vec<LayoutBox> = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let placed = layout_block(
                    ctx,
                    item.node,
                    0.0,
                    0.0,
                    content_width,
                    Some(targets[index]),
                    None,
                    true,
                );
                boxes.push(placed);
            }
            let line_cross = definite_height.unwrap_or_else(|| {
                boxes
                    .iter()
                    .map(|placed| placed.margin.vertical() + placed.rect.height)
                    .fold(0.0f32, f32::max)
            });
            let mut cursor = content_x + start_offset;
            for mut placed in boxes {
                let stretch = align == AlignItems::Stretch
                    && definite_height.is_some()
                    && placed
                        .node
                        .map(|node| styles[node].height.is_auto())
                        .unwrap_or(false);
                if stretch {
                    placed.rect.height = (line_cross - placed.margin.vertical()).max(0.0);
                }
                let outer_cross = placed.margin.vertical() + placed.rect.height;
                let cross_offset = match align {
                    AlignItems::FlexStart | AlignItems::Stretch => 0.0,
                    AlignItems::Center => ((line_cross - outer_cross) / 2.0).max(0.0),
                    AlignItems::FlexEnd => (line_cross - outer_cross).max(0.0),
                };
                let border_x = cursor + placed.margin.left;
                let border_y = content_y + cross_offset + placed.margin.top;
                let dx = border_x - placed.rect.x;
                let dy = border_y - placed.rect.y;
                translate_box(&mut placed, dx, dy);
                cursor += placed.margin.horizontal() + placed.rect.width + gap;
                flow.push(Flow::Block(Box::new(placed)));
            }
            line_cross
        }
        FlexDirection::Column => {
            let mut cursor = content_y + start_offset;
            for (index, item) in items.iter().enumerate() {
                let style = &styles[item.node];
                let width_option = if style.width.is_auto() {
                    None
                } else {
                    Some(style.width.resolve(content_width, style.font_size).max(0.0))
                };
                let mut placed = layout_block(
                    ctx,
                    item.node,
                    0.0,
                    0.0,
                    content_width,
                    width_option,
                    Some(targets[index]),
                    true,
                );
                let outer_cross = placed.margin.horizontal() + placed.rect.width;
                let cross_offset = match align {
                    AlignItems::FlexStart | AlignItems::Stretch => 0.0,
                    AlignItems::Center => ((content_width - outer_cross) / 2.0).max(0.0),
                    AlignItems::FlexEnd => (content_width - outer_cross).max(0.0),
                };
                let border_x = content_x + cross_offset + placed.margin.left;
                let border_y = cursor + placed.margin.top;
                let dx = border_x - placed.rect.x;
                let dy = border_y - placed.rect.y;
                translate_box(&mut placed, dx, dy);
                cursor += placed.margin.vertical() + placed.rect.height + gap;
                flow.push(Flow::Block(Box::new(placed)));
            }
            cursor - content_y
        }
    }
}

/// Computes auto column widths from the max intrinsic width of each cell.
fn compute_column_widths(
    document: &Document,
    styles: &[ComputedStyle],
    cells: &[NodeId],
    content_width: f32,
) -> Vec<f32> {
    if cells.is_empty() {
        return Vec::new();
    }
    let mut intrinsic = vec![0.0f32; cells.len()];
    for (index, cell) in cells.iter().enumerate() {
        let style = &styles[*cell];
        let (margin, padding, border) = box_edges(style, content_width);
        let prefix = margin.horizontal() + padding.horizontal() + border.horizontal();
        let available = (content_width - prefix).max(0.0);
        let inner = intrinsic_content_width(document, styles, *cell, available);
        intrinsic[index] = intrinsic[index].max(prefix + inner);
    }
    let total: f32 = intrinsic.iter().sum();
    if total <= 0.0 {
        return vec![content_width / cells.len() as f32; cells.len()];
    }
    let scale = content_width / total;
    intrinsic.iter().map(|width| width * scale).collect()
}

/// Lays out the cells of a single row. When `column_widths` is `None` the
/// widths are derived from the cells' intrinsic sizes. Returns the row height.
fn layout_table_row(
    ctx: &mut LayoutContext,
    node: NodeId,
    content_x: f32,
    content_y: f32,
    content_width: f32,
    column_widths: Option<&[f32]>,
    flow: &mut Vec<Flow>,
) -> f32 {
    let document = ctx.document;
    let styles = ctx.styles;
    let mut cells: Vec<NodeId> = Vec::new();
    for child in document.children(node) {
        let style = &styles[*child];
        if style.display == Display::None {
            continue;
        }
        if style.display == Display::TableCell {
            cells.push(*child);
        }
    }
    if cells.is_empty() {
        return 0.0;
    }
    let widths = match column_widths {
        Some(widths) => widths.to_vec(),
        None => compute_column_widths(document, styles, &cells, content_width),
    };
    let mut x = content_x;
    let mut placed_cells: Vec<(LayoutBox, f32)> = Vec::new();
    let mut row_height = 0.0f32;
    for (index, cell) in cells.iter().enumerate() {
        let column_width = widths.get(index).copied().unwrap_or(0.0).max(0.0);
        let style = &styles[*cell];
        let (margin, padding, border) = box_edges(style, content_width);
        let prefix = margin.horizontal() + padding.horizontal() + border.horizontal();
        let content = (column_width - prefix).max(0.0);
        let mut placed = layout_block(
            ctx,
            *cell,
            0.0,
            0.0,
            content_width,
            Some(content),
            None,
            true,
        );
        let border_x = x + margin.left;
        let border_y = content_y + margin.top;
        let dx = border_x - placed.rect.x;
        let dy = border_y - placed.rect.y;
        translate_box(&mut placed, dx, dy);
        row_height = row_height.max(margin.vertical() + placed.rect.height);
        placed_cells.push((placed, column_width));
        x += column_width;
    }
    for (placed, _) in placed_cells {
        let outer = placed.margin.vertical() + placed.rect.height;
        let mut placed = placed;
        if outer < row_height {
            placed.rect.height += row_height - outer;
        }
        flow.push(Flow::Block(Box::new(placed)));
    }
    row_height
}

/// Lays out a table wrapper box: rows are distributed vertically, cells
/// horizontally with auto column widths. Border collapsing is not implemented.
fn layout_table_children(
    ctx: &mut LayoutContext,
    node: NodeId,
    content_x: f32,
    content_y: f32,
    content_width: f32,
    flow: &mut Vec<Flow>,
) -> f32 {
    let document = ctx.document;
    let styles = ctx.styles;
    let mut rows: Vec<NodeId> = Vec::new();
    for child in document.children(node) {
        let style = &styles[*child];
        if style.display == Display::None {
            continue;
        }
        if style.position == Position::Absolute {
            ctx.pending.push(PendingAbsolute {
                node: *child,
                static_x: content_x,
                static_y: content_y,
            });
            continue;
        }
        if style.display == Display::TableRow {
            rows.push(*child);
        }
    }
    if rows.is_empty() {
        return 0.0;
    }

    let mut row_cells: Vec<Vec<NodeId>> = Vec::new();
    let mut columns = 0usize;
    for row in &rows {
        let mut cells = Vec::new();
        for child in document.children(*row) {
            let style = &styles[*child];
            if style.display == Display::TableCell {
                cells.push(*child);
            }
        }
        columns = columns.max(cells.len());
        row_cells.push(cells);
    }
    if columns == 0 {
        return 0.0;
    }

    // Intrinsic widths are aggregated per column across rows.
    let mut intrinsic = vec![0.0f32; columns];
    for cells in &row_cells {
        for (index, cell) in cells.iter().enumerate() {
            let style = &styles[*cell];
            let (margin, padding, border) = box_edges(style, content_width);
            let prefix = margin.horizontal() + padding.horizontal() + border.horizontal();
            let available = (content_width - prefix).max(0.0);
            let inner = intrinsic_content_width(document, styles, *cell, available);
            intrinsic[index] = intrinsic[index].max(prefix + inner);
        }
    }
    let total: f32 = intrinsic.iter().sum();
    let widths: Vec<f32> = if total <= 0.0 {
        vec![content_width / columns as f32; columns]
    } else {
        let scale = content_width / total;
        intrinsic.iter().map(|width| width * scale).collect()
    };

    let mut cursor_y = content_y;
    for row_node in &rows {
        let mut cell_flow = Vec::new();
        let row_height = layout_table_row(
            ctx,
            *row_node,
            content_x,
            cursor_y,
            content_width,
            Some(&widths),
            &mut cell_flow,
        );
        if row_height <= 0.0 {
            continue;
        }
        let row_box = styled_container_box(
            document,
            styles,
            *row_node,
            Rect::new(content_x, cursor_y, content_width, row_height),
            cell_flow,
        );
        flow.push(Flow::Block(Box::new(row_box)));
        cursor_y += row_height;
    }
    cursor_y - content_y
}

/// Resolves the used offset for `position: relative`. `left`/`top` win over
/// `right`/`bottom`; percentage offsets resolve against the containing width.
fn relative_offset(start: Length, end: Length, containing: f32, font_size: f32) -> f32 {
    if !start.is_auto() {
        start.resolve(containing, font_size)
    } else if !end.is_auto() {
        -end.resolve(containing, font_size)
    } else {
        0.0
    }
}

fn layout_float(
    ctx: &mut LayoutContext,
    node: NodeId,
    content_x: f32,
    top: f32,
    content_width: f32,
    side: Float,
) -> LayoutBox {
    let style = &ctx.styles[node];
    let border = used_border(style);
    let padding = EdgesPx {
        top: style.padding.top.resolve(content_width, style.font_size),
        right: style.padding.right.resolve(content_width, style.font_size),
        bottom: style.padding.bottom.resolve(content_width, style.font_size),
        left: style.padding.left.resolve(content_width, style.font_size),
    };
    let margin = EdgesPx {
        top: style.margin.top.resolve(content_width, style.font_size),
        right: style.margin.right.resolve(content_width, style.font_size),
        bottom: style.margin.bottom.resolve(content_width, style.font_size),
        left: style.margin.left.resolve(content_width, style.font_size),
    };
    let available =
        (content_width - margin.horizontal() - border.horizontal() - padding.horizontal()).max(0.0);
    let width = if style.width.is_auto() {
        intrinsic_content_width(ctx.document, ctx.styles, node, available).min(available)
    } else {
        style.width.resolve(content_width, style.font_size).max(0.0)
    };
    let border_box_width = width + padding.horizontal() + border.horizontal();
    let containing_x = if side == Float::Left {
        content_x
    } else {
        content_x + content_width - margin.right - border_box_width - margin.left
    };
    layout_block(
        ctx,
        node,
        containing_x,
        top + margin.top,
        content_width,
        Some(width),
        None,
        true,
    )
}

fn layout_absolute(
    ctx: &mut LayoutContext,
    item: &PendingAbsolute,
    containing: &ContainingBlock,
) -> LayoutBox {
    let document = ctx.document;
    let styles = ctx.styles;
    let style = &styles[item.node];
    let border = used_border(style);
    let padding = EdgesPx {
        top: style.padding.top.resolve(containing.width, style.font_size),
        right: style
            .padding
            .right
            .resolve(containing.width, style.font_size),
        bottom: style
            .padding
            .bottom
            .resolve(containing.width, style.font_size),
        left: style
            .padding
            .left
            .resolve(containing.width, style.font_size),
    };
    let margin = EdgesPx {
        top: style.margin.top.resolve(containing.width, style.font_size),
        right: style
            .margin
            .right
            .resolve(containing.width, style.font_size),
        bottom: style
            .margin
            .bottom
            .resolve(containing.width, style.font_size),
        left: style.margin.left.resolve(containing.width, style.font_size),
    };
    let left_auto = style.inset.left.is_auto();
    let right_auto = style.inset.right.is_auto();
    let top_auto = style.inset.top.is_auto();
    let bottom_auto = style.inset.bottom.is_auto();
    let edges = margin.horizontal() + padding.horizontal() + border.horizontal();
    let forced_width = if !style.width.is_auto() {
        style
            .width
            .resolve(containing.width, style.font_size)
            .max(0.0)
    } else if !left_auto && !right_auto {
        (containing.width
            - style.inset.left.resolve(containing.width, style.font_size)
            - style.inset.right.resolve(containing.width, style.font_size)
            - edges)
            .max(0.0)
    } else {
        let available = (containing.width - edges).max(0.0);
        intrinsic_content_width(document, styles, item.node, available).min(available)
    };

    let mut layout_box = layout_block(
        ctx,
        item.node,
        0.0,
        0.0,
        containing.width,
        Some(forced_width),
        None,
        true,
    );

    let width = layout_box.rect.width;
    let x = if !left_auto {
        containing.x
            + style.inset.left.resolve(containing.width, style.font_size)
            + layout_box.margin.left
    } else if !right_auto {
        containing.x + containing.width
            - style.inset.right.resolve(containing.width, style.font_size)
            - layout_box.margin.right
            - width
    } else {
        item.static_x + layout_box.margin.left
    };
    let height = layout_box.rect.height;
    let y = if !top_auto {
        containing.y
            + style.inset.top.resolve(containing.width, style.font_size)
            + layout_box.margin.top
    } else if !bottom_auto {
        containing.y + containing.height
            - style
                .inset
                .bottom
                .resolve(containing.width, style.font_size)
            - layout_box.margin.bottom
            - height
    } else {
        item.static_y + layout_box.margin.top
    };
    let dx = x - layout_box.rect.x;
    let dy = y - layout_box.rect.y;
    translate_box(&mut layout_box, dx, dy);
    layout_box
}

fn translate_box(layout_box: &mut LayoutBox, dx: f32, dy: f32) {
    layout_box.rect.x += dx;
    layout_box.rect.y += dy;
    for flow in &mut layout_box.flow {
        match flow {
            Flow::Block(child) => translate_box(child, dx, dy),
            Flow::Lines(lines) => {
                for line in lines {
                    line.rect.x += dx;
                    line.rect.y += dy;
                    line.baseline += dy;
                    for fragment in line.fragments.iter_mut().chain(line.decorations.iter_mut()) {
                        fragment.rect.x += dx;
                        fragment.rect.y += dy;
                    }
                    for atomic in &mut line.atomics {
                        translate_box(atomic, dx, dy);
                    }
                }
            }
        }
    }
    for positioned in &mut layout_box.positioned {
        translate_box(positioned, dx, dy);
    }
}

/// Collapses two adjoining vertical margins: the larger positive margin plus
/// any negative margin, per the CSS margin collapsing rules.
fn collapse_margins(first: f32, second: f32) -> f32 {
    first.max(0.0).max(second.max(0.0)) + first.min(0.0).min(second.min(0.0))
}

/// Resolves a margin against the containing block width. Percentage margins
/// are treated as zero here to keep margin collapsing independent of layout.
fn resolve_margin(length: Length, font_size: f32) -> f32 {
    length.resolve(0.0, font_size)
}

fn is_blank_text(document: &Document, node: NodeId) -> bool {
    match &document.node(node).data {
        NodeData::Text { data } => data.trim().is_empty(),
        _ => false,
    }
}

fn collapses_through_top(_document: &Document, styles: &[ComputedStyle], node: NodeId) -> bool {
    let style = &styles[node];
    !matches!(
        style.display,
        Display::Flex | Display::Table | Display::TableRow
    ) && used_border(style).top == 0.0
        && style.padding.top.resolve(0.0, style.font_size) == 0.0
}

fn collapses_through_bottom(_document: &Document, styles: &[ComputedStyle], node: NodeId) -> bool {
    let style = &styles[node];
    !matches!(
        style.display,
        Display::Flex | Display::Table | Display::TableRow
    ) && used_border(style).bottom == 0.0
        && style.padding.bottom.resolve(0.0, style.font_size) == 0.0
        && style.height.is_auto()
}

/// The margin that separates a box from preceding content: its own top margin
/// collapsed with the top margins of its first in-flow block descendants.
fn collapsed_margin_top(document: &Document, styles: &[ComputedStyle], node: NodeId) -> f32 {
    let style = &styles[node];
    let own = resolve_margin(style.margin.top, style.font_size);
    if !collapses_through_top(document, styles, node) {
        return own;
    }
    for child in document.children(node) {
        let child_style = &styles[*child];
        if child_style.display == Display::None || is_blank_text(document, *child) {
            continue;
        }
        if child_style.display == Display::Block
            && child_style.position != Position::Absolute
            && child_style.float == Float::None
        {
            return collapse_margins(own, collapsed_margin_top(document, styles, *child));
        }
        return own;
    }
    own
}

/// The margin that separates a box from following content: its own bottom
/// margin collapsed with the bottom margins of its last in-flow block
/// descendants.
fn collapsed_margin_bottom(document: &Document, styles: &[ComputedStyle], node: NodeId) -> f32 {
    let style = &styles[node];
    let own = resolve_margin(style.margin.bottom, style.font_size);
    if !collapses_through_bottom(document, styles, node) {
        return own;
    }
    for child in document.children(node).iter().rev() {
        let child_style = &styles[*child];
        if child_style.display == Display::None || is_blank_text(document, *child) {
            continue;
        }
        if child_style.display == Display::Block
            && child_style.position != Position::Absolute
            && child_style.float == Float::None
        {
            return collapse_margins(own, collapsed_margin_bottom(document, styles, *child));
        }
        return own;
    }
    own
}

#[derive(Clone, Copy, Debug)]
struct InlineStyleSnapshot {
    color: Color,
    font_size: f32,
    bold: bool,
    underline: bool,
}

#[derive(Clone, Debug)]
struct OwnerDecoration {
    node: NodeId,
    background_color: Color,
    border: EdgesPx,
    border_style: Edges<BorderStyle>,
    border_color: Color,
    padding: EdgesPx,
}

#[derive(Clone, Debug)]
struct FlatItem {
    node: NodeId,
    text: Option<String>,
    style: InlineStyleSnapshot,
    width: f32,
    height: f32,
    ascent: f32,
    is_image: bool,
    no_wrap: bool,
    trailing_space: bool,
    owners: Vec<OwnerDecoration>,
    /// Pre-laid-out inline-block box positioned relative to its margin box
    /// origin. When present the item is atomic and `text`/`is_image` are unused.
    atomic: Option<Box<LayoutBox>>,
}

fn snapshot(style: &ComputedStyle) -> InlineStyleSnapshot {
    InlineStyleSnapshot {
        color: style.color,
        font_size: style.font_size,
        bold: style.bold,
        underline: style.underline,
    }
}

fn normalize_text(text: &str, white_space: WhiteSpace) -> String {
    match white_space {
        WhiteSpace::Pre => text.to_owned(),
        _ => {
            let mut output = String::new();
            let mut pending_space = false;
            for character in text.chars() {
                if character.is_whitespace() {
                    pending_space = true;
                    continue;
                }
                if pending_space && !output.is_empty() {
                    output.push(' ');
                }
                pending_space = false;
                output.push(character);
            }
            output
        }
    }
}

fn split_words(text: &str, white_space: WhiteSpace) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    if matches!(white_space, WhiteSpace::Pre) {
        return vec![text.to_owned()];
    }
    text.split(' ')
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

fn collect_inline(
    ctx: &mut LayoutContext,
    node: NodeId,
    owners: &[OwnerDecoration],
    available_width: f32,
    out: &mut Vec<FlatItem>,
) {
    let document = ctx.document;
    let styles = ctx.styles;
    match &document.node(node).data {
        NodeData::Text { data } => {
            let style = &styles[node];
            if style.display == Display::None {
                return;
            }
            let normalized = normalize_text(data, style.white_space);
            let words = split_words(&normalized, style.white_space);
            if words.is_empty() {
                return;
            }
            let metrics = FontMetrics::new(style.font_size as u32);
            let count = words.len();
            for (index, word) in words.into_iter().enumerate() {
                let width = metrics.measure(&word) as f32;
                out.push(FlatItem {
                    node,
                    text: Some(word),
                    style: snapshot(style),
                    width,
                    height: metrics.line_height() as f32,
                    ascent: metrics.ascent() as f32,
                    is_image: false,
                    no_wrap: matches!(style.white_space, WhiteSpace::NoWrap | WhiteSpace::Pre),
                    trailing_space: index + 1 < count,
                    owners: owners.to_vec(),
                    atomic: None,
                });
            }
        }
        NodeData::Element { tag_name, .. } => {
            let style = &styles[node];
            if style.display == Display::None {
                return;
            }
            if tag_name.eq_ignore_ascii_case("img") {
                let width = if style.width.is_auto() {
                    32.0
                } else {
                    style.width.resolve(0.0, style.font_size).max(0.0)
                };
                let height = if style.height.is_auto() {
                    32.0
                } else {
                    style.height.resolve(0.0, style.font_size).max(0.0)
                };
                out.push(FlatItem {
                    node,
                    text: None,
                    style: snapshot(style),
                    width,
                    height,
                    ascent: height,
                    is_image: true,
                    no_wrap: false,
                    trailing_space: false,
                    owners: owners.to_vec(),
                    atomic: None,
                });
                return;
            }
            match style.display {
                Display::Block => {}
                Display::InlineBlock => {
                    if let Some(item) = inline_block_item(ctx, node, available_width) {
                        out.push(item);
                    }
                }
                _ => {
                    let border = used_border(style);
                    let padding = EdgesPx {
                        top: style.padding.top.resolve(0.0, style.font_size),
                        right: style.padding.right.resolve(0.0, style.font_size),
                        bottom: style.padding.bottom.resolve(0.0, style.font_size),
                        left: style.padding.left.resolve(0.0, style.font_size),
                    };
                    let mut child_owners = owners.to_vec();
                    if !style.background_color.is_transparent()
                        || border.vertical() > 0.0
                        || border.horizontal() > 0.0
                        || padding.horizontal() > 0.0
                        || padding.vertical() > 0.0
                    {
                        child_owners.push(OwnerDecoration {
                            node,
                            background_color: style.background_color,
                            border,
                            border_style: style.border_style,
                            border_color: style.border_color,
                            padding,
                        });
                    }
                    for child in document.children(node) {
                        collect_inline(ctx, *child, &child_owners, available_width, out);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Builds an atomic inline-block item. The box is laid out in a fresh block
/// formatting context so its floats and margins stay contained, then measured
/// as a margin box with a baseline taken from its last in-flow line.
fn inline_block_item(
    ctx: &mut LayoutContext,
    node: NodeId,
    available_width: f32,
) -> Option<FlatItem> {
    let document = ctx.document;
    let styles = ctx.styles;
    let style = &styles[node];
    let border = used_border(style);
    let padding = EdgesPx {
        top: style.padding.top.resolve(available_width, style.font_size),
        right: style
            .padding
            .right
            .resolve(available_width, style.font_size),
        bottom: style
            .padding
            .bottom
            .resolve(available_width, style.font_size),
        left: style.padding.left.resolve(available_width, style.font_size),
    };
    let margin = EdgesPx {
        top: style.margin.top.resolve(available_width, style.font_size),
        right: style.margin.right.resolve(available_width, style.font_size),
        bottom: style
            .margin
            .bottom
            .resolve(available_width, style.font_size),
        left: style.margin.left.resolve(available_width, style.font_size),
    };
    let available_content =
        (available_width - margin.horizontal() - border.horizontal() - padding.horizontal())
            .max(0.0);
    let content_width = if style.width.is_auto() {
        intrinsic_content_width(document, styles, node, available_content).min(available_content)
    } else {
        style
            .width
            .resolve(available_width, style.font_size)
            .max(0.0)
    };

    let mut sub = LayoutContext {
        document,
        styles,
        pending: Vec::new(),
        floats: Vec::new(),
    };
    let mut layout_box = layout_block(
        &mut sub,
        node,
        0.0,
        0.0,
        available_width,
        Some(content_width),
        None,
        true,
    );

    // Absolute descendants without a positioned ancestor inside the
    // inline-block use its content box as the containing block. This is a
    // documented deviation: CSS would use the initial containing block.
    if !sub.pending.is_empty() {
        let containing = ContainingBlock {
            x: layout_box.rect.x + layout_box.border.left + layout_box.padding.left,
            y: layout_box.rect.y + layout_box.border.top + layout_box.padding.top,
            width: (layout_box.rect.width
                - layout_box.border.horizontal()
                - layout_box.padding.horizontal())
            .max(0.0),
            height: (layout_box.rect.height
                - layout_box.border.vertical()
                - layout_box.padding.vertical())
            .max(0.0),
        };
        let pending = std::mem::take(&mut sub.pending);
        for item in &pending {
            let absolute = layout_absolute(&mut sub, item, &containing);
            layout_box.positioned.push(absolute);
        }
    }

    let outer_width = layout_box.margin.left + layout_box.rect.width + layout_box.margin.right;
    let outer_height = layout_box.margin.top + layout_box.rect.height + layout_box.margin.bottom;
    let ascent = match last_line_baseline(&layout_box) {
        Some(baseline) => layout_box.margin.top + (baseline - layout_box.rect.y),
        None => outer_height,
    };

    Some(FlatItem {
        node,
        text: None,
        style: snapshot(style),
        width: outer_width,
        height: outer_height,
        ascent,
        is_image: false,
        no_wrap: false,
        trailing_space: false,
        owners: Vec::new(),
        atomic: Some(Box::new(layout_box)),
    })
}

/// Baseline of the last in-flow line box in a subtree, in absolute
/// coordinates, or `None` when the subtree contains no line boxes.
fn last_line_baseline(layout_box: &LayoutBox) -> Option<f32> {
    let mut baseline = None;
    for flow in &layout_box.flow {
        match flow {
            Flow::Block(child) => {
                if let Some(child_baseline) = last_line_baseline(child) {
                    baseline = Some(child_baseline);
                }
            }
            Flow::Lines(lines) => {
                if let Some(line) = lines.last() {
                    baseline = Some(line.baseline);
                }
            }
        }
    }
    baseline
}

/// Maximum content width of a box, approximated by the sum of its inline item
/// widths. Blocks with block-level children fall back to `available`.
fn intrinsic_content_width(
    document: &Document,
    styles: &[ComputedStyle],
    node: NodeId,
    available: f32,
) -> f32 {
    let mut ctx = LayoutContext {
        document,
        styles,
        pending: Vec::new(),
        floats: Vec::new(),
    };
    let mut items = Vec::new();
    for child in document.children(node) {
        collect_inline(&mut ctx, *child, &[], available, &mut items);
    }
    if items.is_empty() {
        return available;
    }
    let mut width: f32 = 0.0;
    for item in &items {
        width += item.width;
        if item.trailing_space {
            width += FontMetrics::new(item.style.font_size as u32).advance() as f32;
        }
    }
    width
}

/// Intersects a candidate line's vertical band with the active floats and
/// returns the available horizontal range.
fn float_band(
    floats: &[FloatItem],
    top: f32,
    bottom: f32,
    base_x: f32,
    base_width: f32,
) -> (f32, f32) {
    let mut left = base_x;
    let mut right = base_x + base_width;
    for float in floats {
        if float.rect.bottom() <= top || float.rect.y >= bottom {
            continue;
        }
        if float.left {
            left = left.max(float.rect.right());
        } else {
            right = right.min(float.rect.x);
        }
    }
    if right <= left {
        (base_x, base_x + base_width)
    } else {
        (left, right)
    }
}

struct LineBuilder {
    base_x: f32,
    base_width: f32,
    content_x: f32,
    content_width: f32,
    line_top: f32,
    line_x: f32,
    used_width: f32,
    pending: Vec<(FlatItem, f32)>,
    max_height: f32,
    max_ascent: f32,
    has_content: bool,
    text_align: TextAlign,
    floats: Vec<FloatItem>,
    lines: Vec<LineBox>,
}

impl LineBuilder {
    fn new(
        content_x: f32,
        content_width: f32,
        start_y: f32,
        text_align: TextAlign,
        floats: &[FloatItem],
    ) -> Self {
        Self {
            base_x: content_x,
            base_width: content_width,
            content_x,
            content_width,
            line_top: start_y,
            line_x: content_x,
            used_width: 0.0,
            pending: Vec::new(),
            max_height: 0.0,
            max_ascent: 0.0,
            has_content: false,
            text_align,
            floats: floats.to_vec(),
            lines: Vec::new(),
        }
    }

    /// Starts a fresh line, shortening it around active floats.
    fn begin_line(&mut self, line_height: f32) {
        let (left, right) = float_band(
            &self.floats,
            self.line_top,
            self.line_top + line_height.max(1.0),
            self.base_x,
            self.base_width,
        );
        self.content_x = left;
        self.content_width = (right - left).max(0.0);
        self.line_x = left;
    }

    fn add(&mut self, item: FlatItem, x: f32) {
        self.max_height = self.max_height.max(item.height);
        self.max_ascent = self.max_ascent.max(item.ascent);
        self.used_width = self.used_width.max(x + item.width - self.content_x);
        self.pending.push((item, x));
        self.has_content = true;
    }

    fn line_width(&self) -> f32 {
        self.used_width.min(self.content_width)
    }

    fn flush(&mut self) {
        if !self.has_content {
            return;
        }
        let baseline = self.line_top + self.max_ascent;
        let alignment_offset = match self.text_align {
            TextAlign::Left => 0.0,
            TextAlign::Center => ((self.content_width - self.line_width()) / 2.0).max(0.0),
            TextAlign::Right => (self.content_width - self.line_width()).max(0.0),
        };
        let mut fragments = Vec::new();
        let mut atomics = Vec::new();
        let mut owner_rects: Vec<(NodeId, Rect, OwnerDecoration)> = Vec::new();
        for (mut item, x) in self.pending.drain(..) {
            let y = baseline - item.ascent;
            let rect = Rect::new(x + alignment_offset, y, item.width, item.height);
            if let Some(mut atomic) = item.atomic.take() {
                // The box was laid out with its margin box at the origin.
                translate_box(&mut atomic, rect.x, rect.y);
                atomics.push(*atomic);
                continue;
            }
            for owner in &item.owners {
                match owner_rects
                    .iter_mut()
                    .find(|(node, _, _)| *node == owner.node)
                {
                    Some((_, existing, _)) => *existing = existing.union(rect),
                    None => owner_rects.push((owner.node, rect, owner.clone())),
                }
            }
            let kind = if let Some(text) = item.text {
                FragmentKind::Text {
                    text,
                    bold: item.style.bold,
                }
            } else if item.is_image {
                FragmentKind::Image
            } else {
                FragmentKind::Text {
                    text: String::new(),
                    bold: false,
                }
            };
            fragments.push(InlineFragment {
                node: item.node,
                rect,
                kind,
                color: item.style.color,
                font_size: item.style.font_size,
                underline: item.style.underline,
                background_color: Color::TRANSPARENT,
                border: EdgesPx::default(),
                border_style: Edges::all(BorderStyle::None),
                border_color: Color::TRANSPARENT,
            });
        }
        let mut decorations = Vec::new();
        for (node, rect, owner) in owner_rects {
            let expanded = rect
                .expand(
                    owner.padding.top,
                    owner.padding.right,
                    owner.padding.bottom,
                    owner.padding.left,
                )
                .expand(
                    owner.border.top,
                    owner.border.right,
                    owner.border.bottom,
                    owner.border.left,
                );
            decorations.push(InlineFragment {
                node,
                rect: Rect::new(
                    expanded.x + alignment_offset,
                    expanded.y,
                    expanded.width,
                    expanded.height,
                ),
                kind: FragmentKind::Decoration,
                color: owner.border_color,
                font_size: 0.0,
                underline: false,
                background_color: owner.background_color,
                border: owner.border,
                border_style: owner.border_style,
                border_color: owner.border_color,
            });
        }
        self.lines.push(LineBox {
            rect: Rect::new(
                self.content_x,
                self.line_top,
                self.line_width(),
                self.max_height,
            ),
            baseline,
            fragments,
            decorations,
            atomics,
        });
        self.line_top += self.max_height;
        self.line_x = self.content_x;
        self.used_width = 0.0;
        self.max_height = 0.0;
        self.max_ascent = 0.0;
        self.has_content = false;
    }
}

fn layout_inline(
    ctx: &mut LayoutContext,
    children: &[NodeId],
    content_x: f32,
    start_y: f32,
    content_width: f32,
    text_align: TextAlign,
) -> (Vec<LineBox>, f32) {
    let mut items = Vec::new();
    for child in children {
        collect_inline(ctx, *child, &[], content_width, &mut items);
    }
    if items.is_empty() {
        return (Vec::new(), 0.0);
    }
    let mut builder = LineBuilder::new(content_x, content_width, start_y, text_align, &ctx.floats);
    for item in items {
        if !builder.has_content {
            builder.begin_line(item.height);
        }
        let space = if item.trailing_space {
            FontMetrics::new(item.style.font_size as u32).advance() as f32
        } else {
            0.0
        };
        let overflow = builder.has_content
            && !item.no_wrap
            && builder.line_x + item.width > builder.content_x + builder.content_width;
        if overflow {
            builder.flush();
            builder.begin_line(item.height);
        }
        let x = builder.line_x;
        builder.line_x += item.width + space;
        builder.add(item, x);
    }
    builder.flush();
    (builder.lines, builder.line_top - start_y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vhe_css::parse_stylesheet;
    use vhe_style::compute_styles;

    const PAGE: &str = r#"
        <html><head><style>
            body { margin: 0; font-size: 16px; color: #000000; }
            .card { width: 200px; margin: 10px; padding: 5px; border: 2px solid #333333; background: #eeeeee; }
            .badge { background: #ffee00; border: 1px solid #333333; padding: 2px; }
        </style></head>
        <body>
            <h1>Title</h1>
            <p>Hello <span class="badge">badge</span> world</p>
            <div class="card">Card text</div>
            <img src="x.png" width="40" height="20">
        </body></html>
    "#;

    fn layout_page(page: &str, width: f32) -> (Document, Layout) {
        let document = vhe_html::parse(page);
        let style_text = document
            .find_elements("style")
            .into_iter()
            .map(|node| document.text_content(node))
            .collect::<Vec<_>>()
            .join("\n");
        let author = parse_stylesheet(&style_text);
        let styles = compute_styles(&document, &author);
        let layout = layout_document(&document, &styles, width, 600.0);
        (document, layout)
    }

    fn build() -> (Document, Layout) {
        layout_page(PAGE, 400.0)
    }

    fn find_box<'a>(root: &'a LayoutBox, tag: &str) -> Option<&'a LayoutBox> {
        if root.tag.as_deref() == Some(tag) {
            return Some(root);
        }
        for flow in &root.flow {
            if let Flow::Block(child) = flow {
                if let Some(found) = find_box(child, tag) {
                    return Some(found);
                }
            }
        }
        for positioned in &root.positioned {
            if let Some(found) = find_box(positioned, tag) {
                return Some(found);
            }
        }
        None
    }

    fn find_box_by_node(root: &LayoutBox, node: NodeId) -> Option<&LayoutBox> {
        if root.node == Some(node) {
            return Some(root);
        }
        for flow in &root.flow {
            if let Flow::Block(child) = flow {
                if let Some(found) = find_box_by_node(child, node) {
                    return Some(found);
                }
            }
        }
        for positioned in &root.positioned {
            if let Some(found) = find_box_by_node(positioned, node) {
                return Some(found);
            }
        }
        None
    }

    fn node_with_class(document: &Document, tag: &str, class: &str) -> NodeId {
        document
            .find(|node| {
                matches!(
                    &node.data,
                    NodeData::Element { tag_name, attributes }
                        if tag_name.eq_ignore_ascii_case(tag)
                            && attributes.iter().any(|attribute| {
                                attribute.name == "class"
                                    && attribute
                                        .value
                                        .split_whitespace()
                                        .any(|token| token == class)
                            })
                )
            })
            .expect("element with class should exist")
    }

    fn collect_lines<'a>(root: &'a LayoutBox, out: &mut Vec<&'a LineBox>) {
        for flow in &root.flow {
            match flow {
                Flow::Block(child) => collect_lines(child, out),
                Flow::Lines(lines) => out.extend(lines.iter()),
            }
        }
        for positioned in &root.positioned {
            collect_lines(positioned, out);
        }
    }

    #[test]
    fn lays_out_block_box_geometry() {
        let (_document, layout) = build();
        let root = layout.root.as_ref().unwrap();
        let card = find_box(root, "div").unwrap();
        assert_eq!(card.rect.x, 10.0);
        assert!(card.rect.y > 0.0);
        assert_eq!(card.rect.width, 200.0 + 10.0 + 4.0);
        assert_eq!(card.rect.height, 16.0 + 10.0 + 4.0);
        assert_eq!(card.margin.top, 10.0);
        assert_eq!(card.padding.left, 5.0);
        assert_eq!(card.border.left, 2.0);
    }

    #[test]
    fn produces_text_line_fragments() {
        let (_document, layout) = build();
        let root = layout.root.as_ref().unwrap();
        let mut lines = Vec::new();
        collect_lines(root, &mut lines);
        let texts: Vec<String> = lines
            .iter()
            .flat_map(|line| line.fragments.iter())
            .filter_map(|fragment| match &fragment.kind {
                FragmentKind::Text { text, .. } if !text.is_empty() => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&"Title".to_owned()));
        assert!(texts.contains(&"Hello".to_owned()));
        assert!(texts.contains(&"badge".to_owned()));
        assert!(texts.contains(&"Card".to_owned()));
    }

    #[test]
    fn lays_out_inline_badge_decoration() {
        let (_document, layout) = build();
        let root = layout.root.as_ref().unwrap();
        let mut lines = Vec::new();
        collect_lines(root, &mut lines);
        let decorations: Vec<&InlineFragment> = lines
            .iter()
            .flat_map(|line| line.decorations.iter())
            .collect();
        assert_eq!(decorations.len(), 1);
        assert_eq!(
            decorations[0].background_color,
            Color::rgb(0xff, 0xee, 0x00)
        );
        assert!(decorations[0].rect.width > 0.0);
    }

    #[test]
    fn sizes_images_from_presentational_hints() {
        let (_document, layout) = build();
        let root = layout.root.as_ref().unwrap();
        let mut lines = Vec::new();
        collect_lines(root, &mut lines);
        let image = lines
            .iter()
            .flat_map(|line| line.fragments.iter())
            .find(|fragment| fragment.kind == FragmentKind::Image)
            .unwrap();
        assert_eq!(image.rect.width, 40.0);
        assert_eq!(image.rect.height, 20.0);
    }

    #[test]
    fn splits_long_paragraphs_into_multiple_lines() {
        let page = r#"
            <html><head><style>
                body { margin: 0; font-size: 16px; }
                p { width: 60px; margin: 0; }
            </style></head>
            <body><p>one two three four</p></body></html>
        "#;
        let (_document, layout) = layout_page(page, 200.0);
        let root = layout.root.as_ref().unwrap();
        let mut lines = Vec::new();
        collect_lines(root, &mut lines);
        assert!(lines.len() >= 3);
    }

    #[test]
    fn resolves_percentage_width_and_padding() {
        let page = r#"
            <html><head><style>
                body { margin: 0; }
                div { width: 50%; padding: 10%; }
            </style></head>
            <body><div>text</div></body></html>
        "#;
        let (_document, layout) = layout_page(page, 200.0);
        let root = layout.root.as_ref().unwrap();
        let block = find_box(root, "div").unwrap();
        assert_eq!(block.padding.left, 20.0);
        assert_eq!(block.rect.width, 100.0 + 40.0);
    }

    #[test]
    fn collapses_adjacent_block_margins() {
        let page = r#"
            <html><head><style>
                body { margin: 0; font-size: 16px; }
                .a { margin: 0 0 20px 0; height: 16px; }
                .b { margin: 10px 0 0 0; height: 16px; }
            </style></head>
            <body><div class="a"></div><div class="b"></div></body></html>
        "#;
        let (document, layout) = layout_page(page, 400.0);
        let root = layout.root.as_ref().unwrap();
        let a = find_box_by_node(root, node_with_class(&document, "div", "a")).unwrap();
        let b = find_box_by_node(root, node_with_class(&document, "div", "b")).unwrap();
        assert_eq!(b.rect.y - a.rect.bottom(), 20.0);
    }

    #[test]
    fn collapses_parent_and_first_child_margins() {
        let page = r#"
            <html><head><style>
                body { margin: 0; font-size: 16px; }
                .outer { margin-top: 12px; }
                .inner { margin-top: 24px; height: 16px; }
            </style></head>
            <body><div class="outer"><div class="inner"></div></div></body></html>
        "#;
        let (document, layout) = layout_page(page, 400.0);
        let root = layout.root.as_ref().unwrap();
        let outer = find_box_by_node(root, node_with_class(&document, "div", "outer")).unwrap();
        let inner = find_box_by_node(root, node_with_class(&document, "div", "inner")).unwrap();
        assert_eq!(outer.rect.y, 24.0);
        assert_eq!(inner.rect.y, 24.0);
    }

    #[test]
    fn applies_relative_position_offset() {
        let page = r#"
            <html><head><style>
                body { margin: 0; }
                .rel { position: relative; left: 10px; top: 5px; height: 16px; }
            </style></head>
            <body><div class="rel"></div></body></html>
        "#;
        let (document, layout) = layout_page(page, 400.0);
        let root = layout.root.as_ref().unwrap();
        let rel = find_box_by_node(root, node_with_class(&document, "div", "rel")).unwrap();
        assert_eq!(rel.rect.x, 10.0);
        assert_eq!(rel.rect.y, 5.0);
    }

    #[test]
    fn positions_absolute_against_positioned_ancestor() {
        let page = r#"
            <html><head><style>
                body { margin: 0; }
                .wrap { position: relative; width: 200px; height: 100px; }
                .abs { position: absolute; left: 10px; top: 20px; width: 50px; height: 30px; }
            </style></head>
            <body><div class="wrap"><div class="abs"></div></div></body></html>
        "#;
        let (document, layout) = layout_page(page, 400.0);
        let root = layout.root.as_ref().unwrap();
        let wrap = find_box_by_node(root, node_with_class(&document, "div", "wrap")).unwrap();
        let absolute = find_box_by_node(root, node_with_class(&document, "div", "abs"))
            .expect("absolute box should be laid out");
        assert_eq!(absolute.rect.x, wrap.rect.x + 10.0);
        assert_eq!(absolute.rect.y, wrap.rect.y + 20.0);
        assert_eq!(absolute.rect.width, 50.0);
        assert_eq!(absolute.rect.height, 30.0);
        assert_eq!(wrap.positioned.len(), 1);
    }

    #[test]
    fn shortens_lines_next_to_floats() {
        let page = r#"
            <html><head><style>
                body { margin: 0; font-size: 16px; }
                .f { float: left; width: 100px; height: 40px; }
                p { margin: 0; }
            </style></head>
            <body><div class="f"></div><p>flowing text beside a float</p></body></html>
        "#;
        let (document, layout) = layout_page(page, 400.0);
        let root = layout.root.as_ref().unwrap();
        let float_box = find_box_by_node(root, node_with_class(&document, "div", "f")).unwrap();
        assert_eq!(float_box.rect.x, 0.0);
        assert_eq!(float_box.rect.width, 100.0);
        let mut lines = Vec::new();
        collect_lines(root, &mut lines);
        assert!(!lines.is_empty());
        assert!(lines[0].rect.x >= 100.0, "line x={}", lines[0].rect.x);
    }

    #[test]
    fn lays_out_inline_block_as_atomic_box() {
        let page = r#"
            <html><head><style>
                body { margin: 0; font-size: 16px; }
                p { margin: 0; }
                .ib { display: inline-block; width: 60px; height: 20px; padding: 5px; border: 2px solid #333333; margin: 0 10px; }
            </style></head>
            <body><p>before <span class="ib">in</span> after</p></body></html>
        "#;
        let (_document, layout) = layout_page(page, 400.0);
        let root = layout.root.as_ref().unwrap();
        let mut lines = Vec::new();
        collect_lines(root, &mut lines);
        assert_eq!(lines.len(), 1, "expected a single line");
        let line = &lines[0];
        assert_eq!(line.atomics.len(), 1, "inline-block should be atomic");
        let atomic = &line.atomics[0];
        // Content 60 + padding 10 + border 4.
        assert_eq!(atomic.rect.width, 60.0 + 10.0 + 4.0);
        assert_eq!(atomic.rect.height, 20.0 + 10.0 + 4.0);
        let after = line
            .fragments
            .iter()
            .find(|fragment| {
                matches!(&fragment.kind, FragmentKind::Text { text, .. } if text.as_str() == "after")
            })
            .expect("expected the trailing text fragment");
        let margin_right = atomic.rect.x + atomic.rect.width + 10.0;
        assert!(
            after.rect.x >= margin_right - 0.01,
            "after.x={} margin_right={}",
            after.rect.x,
            margin_right
        );
    }
}
