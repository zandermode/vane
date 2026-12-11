//! Paint display list produced from a layout tree.

use vhe_layout::{EdgesPx, Flow, FragmentKind, InlineFragment, Layout, LayoutBox, LineBox, Rect};
use vhe_style::{BorderStyle, Color, Transform2D};

#[derive(Clone, Debug, PartialEq)]
pub enum PaintCommand {
    FillRect {
        rect: Rect,
        color: Color,
    },
    FillText {
        x: f32,
        baseline: f32,
        text: String,
        color: Color,
        font_size: f32,
        bold: bool,
    },
    ImagePlaceholder {
        rect: Rect,
    },
}

/// Accumulated paint-time transform and opacity. Transforms apply to painting
/// only; the layout tree is never rewritten. The transform origin is the
/// top-left corner of the transformed box (not the CSS default 50% 50%).
#[derive(Clone, Copy, Debug)]
struct PaintTransform {
    translate_x: f32,
    translate_y: f32,
    scale_x: f32,
    scale_y: f32,
    alpha: f32,
}

impl PaintTransform {
    fn identity() -> Self {
        Self {
            translate_x: 0.0,
            translate_y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            alpha: 1.0,
        }
    }

    fn child(self, transform: Transform2D, opacity: f32) -> Self {
        Self {
            translate_x: self.translate_x + self.scale_x * transform.translate_x,
            translate_y: self.translate_y + self.scale_y * transform.translate_y,
            scale_x: self.scale_x * transform.scale_x,
            scale_y: self.scale_y * transform.scale_y,
            alpha: self.alpha * opacity,
        }
    }

    fn rect(self, rect: Rect) -> Rect {
        let x1 = self.translate_x + rect.x * self.scale_x;
        let y1 = self.translate_y + rect.y * self.scale_y;
        let x2 = self.translate_x + (rect.x + rect.width) * self.scale_x;
        let y2 = self.translate_y + (rect.y + rect.height) * self.scale_y;
        Rect::new(x1.min(x2), y1.min(y2), (x2 - x1).abs(), (y2 - y1).abs())
    }

    fn point(self, x: f32, y: f32) -> (f32, f32) {
        (
            self.translate_x + x * self.scale_x,
            self.translate_y + y * self.scale_y,
        )
    }

    fn color(self, color: Color) -> Color {
        let alpha = (color.a as f32 * self.alpha).round().clamp(0.0, 255.0) as u8;
        Color {
            r: color.r,
            g: color.g,
            b: color.b,
            a: alpha,
        }
    }
}

pub fn build_paint_list(layout: &Layout) -> Vec<PaintCommand> {
    let mut commands = Vec::new();
    let transform = PaintTransform::identity();
    if let Some(root) = &layout.root {
        paint_box(root, transform, &mut commands);
    }
    // Absolutely positioned boxes without a positioned ancestor paint last.
    for positioned in &layout.positioned {
        paint_box(positioned, transform, &mut commands);
    }
    commands
}

fn paint_box(layout_box: &LayoutBox, transform: PaintTransform, commands: &mut Vec<PaintCommand>) {
    let local = transform.child(layout_box.transform, layout_box.opacity);
    let rect = local.rect(layout_box.rect);
    if !layout_box.background_color.is_transparent() {
        fill(commands, rect, local.color(layout_box.background_color));
    }
    let border = EdgesPx {
        top: layout_box.border.top * local.scale_y.abs(),
        right: layout_box.border.right * local.scale_x.abs(),
        bottom: layout_box.border.bottom * local.scale_y.abs(),
        left: layout_box.border.left * local.scale_x.abs(),
    };
    paint_borders(
        rect,
        border,
        layout_box.border_style,
        local.color(layout_box.border_color),
        commands,
    );
    for flow in &layout_box.flow {
        match flow {
            Flow::Block(child) => paint_box(child, local, commands),
            Flow::Lines(lines) => {
                for line in lines {
                    paint_line(line, local, commands);
                }
            }
        }
    }
    // Positioned descendants paint above in-flow content.
    for positioned in &layout_box.positioned {
        paint_box(positioned, local, commands);
    }
}

fn paint_borders(
    rect: Rect,
    border: EdgesPx,
    styles: vhe_style::Edges<BorderStyle>,
    color: Color,
    commands: &mut Vec<PaintCommand>,
) {
    let inner_height = (rect.height - border.top - border.bottom).max(0.0);
    let sides = [
        (
            Rect::new(rect.x, rect.y, rect.width, border.top),
            styles.top,
        ),
        (
            Rect::new(
                rect.x,
                rect.y + rect.height - border.bottom,
                rect.width,
                border.bottom,
            ),
            styles.bottom,
        ),
        (
            Rect::new(rect.x, rect.y + border.top, border.left, inner_height),
            styles.left,
        ),
        (
            Rect::new(
                rect.x + rect.width - border.right,
                rect.y + border.top,
                border.right,
                inner_height,
            ),
            styles.right,
        ),
    ];
    for (side, style) in sides {
        paint_border_side(commands, side, style, color);
    }
}

fn fill(commands: &mut Vec<PaintCommand>, rect: Rect, color: Color) {
    if rect.width > 0.0 && rect.height > 0.0 {
        commands.push(PaintCommand::FillRect { rect, color });
    }
}

fn paint_border_side(
    commands: &mut Vec<PaintCommand>,
    rect: Rect,
    style: BorderStyle,
    color: Color,
) {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    match style {
        BorderStyle::None | BorderStyle::Hidden => {}
        BorderStyle::Solid => fill(commands, rect, color),
        BorderStyle::Double => paint_double(commands, rect, color),
        BorderStyle::Dashed | BorderStyle::Dotted => paint_striped(commands, rect, style, color),
    }
}

/// Dashed and dotted side painting. The dash geometry is derived from the
/// border thickness so it stays visible at every width.
fn paint_striped(commands: &mut Vec<PaintCommand>, rect: Rect, style: BorderStyle, color: Color) {
    let thickness = rect.width.min(rect.height).max(1.0);
    let (dash, gap) = match style {
        BorderStyle::Dotted => (thickness, thickness),
        _ => ((thickness * 3.0).max(2.0), (thickness * 2.0).max(1.0)),
    };
    let horizontal = rect.width >= rect.height;
    let total = if horizontal { rect.width } else { rect.height };
    let mut offset = 0.0;
    while offset < total {
        let length = dash.min(total - offset);
        let segment = if horizontal {
            Rect::new(rect.x + offset, rect.y, length, thickness)
        } else {
            Rect::new(rect.x, rect.y + offset, thickness, length)
        };
        fill(commands, segment, color);
        offset += dash + gap;
    }
}

/// `double` draws two thin bands on the outer and inner edges of the side.
fn paint_double(commands: &mut Vec<PaintCommand>, rect: Rect, color: Color) {
    let thickness = rect.width.min(rect.height);
    let stripe = (thickness / 3.0).max(1.0);
    if rect.width >= rect.height {
        fill(
            commands,
            Rect::new(rect.x, rect.y, rect.width, stripe),
            color,
        );
        fill(
            commands,
            Rect::new(rect.x, rect.y + rect.height - stripe, rect.width, stripe),
            color,
        );
    } else {
        fill(
            commands,
            Rect::new(rect.x, rect.y, stripe, rect.height),
            color,
        );
        fill(
            commands,
            Rect::new(rect.x + rect.width - stripe, rect.y, stripe, rect.height),
            color,
        );
    }
}

fn paint_line(line: &LineBox, transform: PaintTransform, commands: &mut Vec<PaintCommand>) {
    for decoration in &line.decorations {
        paint_inline_decoration(decoration, transform, commands);
    }
    let baseline_y = transform.translate_y + line.baseline * transform.scale_y;
    for fragment in &line.fragments {
        match &fragment.kind {
            FragmentKind::Text { text, bold } => {
                if text.is_empty() {
                    continue;
                }
                let (x, _) = transform.point(fragment.rect.x, 0.0);
                commands.push(PaintCommand::FillText {
                    x,
                    baseline: baseline_y,
                    text: text.clone(),
                    color: transform.color(fragment.color),
                    font_size: fragment.font_size * transform.scale_y.abs(),
                    bold: *bold,
                });
                if fragment.underline {
                    let thickness = (fragment.font_size / 16.0).max(1.0) * transform.scale_y.abs();
                    let rect = transform.rect(Rect::new(
                        fragment.rect.x,
                        line.baseline + thickness,
                        fragment.rect.width,
                        thickness,
                    ));
                    commands.push(PaintCommand::FillRect {
                        rect,
                        color: transform.color(fragment.color),
                    });
                }
            }
            FragmentKind::Image => {
                commands.push(PaintCommand::ImagePlaceholder {
                    rect: transform.rect(fragment.rect),
                });
            }
            FragmentKind::Decoration => {}
        }
    }
    for atomic in &line.atomics {
        paint_box(atomic, transform, commands);
    }
}

fn paint_inline_decoration(
    fragment: &InlineFragment,
    transform: PaintTransform,
    commands: &mut Vec<PaintCommand>,
) {
    if !fragment.background_color.is_transparent() {
        fill(
            commands,
            transform.rect(fragment.rect),
            transform.color(fragment.background_color),
        );
    }
    let border = EdgesPx {
        top: fragment.border.top * transform.scale_y.abs(),
        right: fragment.border.right * transform.scale_x.abs(),
        bottom: fragment.border.bottom * transform.scale_y.abs(),
        left: fragment.border.left * transform.scale_x.abs(),
    };
    let rect = transform.rect(fragment.rect);
    let inner_height = (rect.height - border.top - border.bottom).max(0.0);
    let sides = [
        (
            Rect::new(rect.x, rect.y, rect.width, border.top),
            fragment.border_style.top,
        ),
        (
            Rect::new(
                rect.x,
                rect.y + rect.height - border.bottom,
                rect.width,
                border.bottom,
            ),
            fragment.border_style.bottom,
        ),
        (
            Rect::new(rect.x, rect.y + border.top, border.left, inner_height),
            fragment.border_style.left,
        ),
        (
            Rect::new(
                rect.x + rect.width - border.right,
                rect.y + border.top,
                border.right,
                inner_height,
            ),
            fragment.border_style.right,
        ),
    ];
    for (side, style) in sides {
        paint_border_side(
            commands,
            side,
            style,
            transform.color(fragment.border_color),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vhe_layout::EdgesPx;
    use vhe_style::{Edges, Position, Transform2D};

    fn layout_with_border(style: BorderStyle, width: f32) -> Layout {
        let layout_box = LayoutBox {
            node: None,
            tag: None,
            rect: Rect::new(0.0, 0.0, 100.0, 50.0),
            margin: EdgesPx::default(),
            padding: EdgesPx::default(),
            border: EdgesPx::all(width),
            border_style: Edges::all(style),
            background_color: Color::TRANSPARENT,
            border_color: Color::rgb(0, 0, 0),
            position: Position::Static,
            opacity: 1.0,
            transform: Transform2D::identity(),
            flow: Vec::new(),
            positioned: Vec::new(),
            input: None,
        };
        Layout {
            viewport_width: 100.0,
            viewport_height: 50.0,
            root: Some(layout_box),
            positioned: Vec::new(),
        }
    }

    fn fills(commands: &[PaintCommand]) -> Vec<(Rect, Color)> {
        commands
            .iter()
            .filter_map(|command| match command {
                PaintCommand::FillRect { rect, color } => Some((*rect, *color)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn paints_dashed_borders_as_segments() {
        let layout = layout_with_border(BorderStyle::Dashed, 2.0);
        let commands = build_paint_list(&layout);
        let segments = fills(&commands);
        assert!(
            segments.len() > 4,
            "dashed border should emit multiple segments, got {}",
            segments.len()
        );
        for (rect, _) in segments {
            assert!(rect.width.min(rect.height) <= 2.0 + f32::EPSILON);
        }
    }

    #[test]
    fn skips_none_borders() {
        let layout = layout_with_border(BorderStyle::None, 3.0);
        assert!(build_paint_list(&layout).is_empty());
    }

    #[test]
    fn paints_double_borders_as_two_bands() {
        let layout = layout_with_border(BorderStyle::Double, 6.0);
        let commands = build_paint_list(&layout);
        let bands = fills(&commands);
        assert_eq!(bands.len(), 8);
        for (rect, _) in bands {
            assert!((rect.width.min(rect.height) - 2.0).abs() < f32::EPSILON);
        }
    }
}
