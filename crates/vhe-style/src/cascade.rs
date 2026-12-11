//! Cascade, selector matching and computed style construction.

use vhe_css::{
    Combinator, Declaration, Selector, Specificity, StyleSheet, ValueComponent, parse_declarations,
    parse_stylesheet,
};
use vhe_html::{Document, NodeData, NodeId};

use crate::values::{
    AlignItems, BorderStyle, Color, ComputedStyle, Display, Edges, FlexDirection, Float,
    JustifyContent, Length, Position, TextAlign, Transform2D, WhiteSpace,
};

/// User-agent stylesheet for the elements supported in Phase 1. It is parsed
/// by the same CSS parser as author styles, so cascade behaviour stays uniform.
pub const USER_AGENT_CSS: &str = r#"
html, body, div, p, h1, h2, h3, h4, h5, h6, ul, ol, li, header, footer,
section, article, nav, main, blockquote, pre, hr, figure, figcaption, form,
fieldset, dl, dt, dd { display: block; }
head, title, style, script, meta, link, base, noscript { display: none; }
table { display: table; }
tr { display: table-row; }
td, th { display: table-cell; padding: 1px; }
th { font-weight: bold; text-align: center; }
body { margin: 8px; font-size: 16px; color: #000000; }
h1 { font-size: 32px; margin: 21px 0; font-weight: bold; }
h2 { font-size: 24px; margin: 19px 0; font-weight: bold; }
h3 { font-size: 18px; margin: 18px 0; font-weight: bold; }
h4, h5, h6 { font-size: 16px; margin: 16px 0; font-weight: bold; }
p { margin: 16px 0; }
a { color: #0000ee; text-decoration: underline; }
strong, b { font-weight: bold; }
code, pre { white-space: pre; }
img { display: inline-block; }
span, em, i, code, small, sub, sup, label, strong, b, a { display: inline; }
ul, ol { margin: 16px 0; padding-left: 32px; }
li { display: block; }
hr { display: block; margin: 8px 0; border: 1px solid #999999; height: 0; }
"#;

pub fn user_agent_stylesheet() -> StyleSheet {
    parse_stylesheet(USER_AGENT_CSS)
}

/// Computes a style for every node in the document. Text and comment nodes
/// inherit the visual properties of their parent so layout can look them up
/// directly by node id.
pub fn compute_styles(document: &Document, author: &StyleSheet) -> Vec<ComputedStyle> {
    compute_styles_with(document, &user_agent_stylesheet(), author)
}

pub fn compute_styles_with(
    document: &Document,
    user_agent: &StyleSheet,
    author: &StyleSheet,
) -> Vec<ComputedStyle> {
    let mut styles = vec![ComputedStyle::initial(); document.len()];
    let root = document.root();
    let initial = ComputedStyle::initial();
    walk(document, root, &initial, user_agent, author, &mut styles);
    styles
}

/// Recomputes the style of `root` and every descendant in place, inheriting
/// from `root`'s already-computed parent style.
///
/// This is the incremental half of the style engine: selectors in the supported
/// subset only look at an element and its ancestors, so recomputing one subtree
/// cannot affect nodes outside it.
pub fn restyle_subtree(
    document: &Document,
    author: &StyleSheet,
    styles: &mut Vec<ComputedStyle>,
    root: NodeId,
) {
    let user_agent = user_agent_stylesheet();
    restyle_subtree_with(document, &user_agent, author, styles, root);
}

pub fn restyle_subtree_with(
    document: &Document,
    user_agent: &StyleSheet,
    author: &StyleSheet,
    styles: &mut Vec<ComputedStyle>,
    root: NodeId,
) {
    if styles.len() < document.len() {
        styles.resize(document.len(), ComputedStyle::initial());
    }
    let parent_style = document
        .parent(root)
        .and_then(|parent| styles.get(parent).cloned())
        .unwrap_or_else(ComputedStyle::initial);
    walk(document, root, &parent_style, user_agent, author, styles);
}

/// Restyles a set of dirty roots, skipping any root nested inside another.
pub fn restyle_roots(
    document: &Document,
    author: &StyleSheet,
    styles: &mut Vec<ComputedStyle>,
    roots: &[NodeId],
) {
    let user_agent = user_agent_stylesheet();
    if styles.len() < document.len() {
        styles.resize(document.len(), ComputedStyle::initial());
    }
    for root in roots {
        if *root >= document.len() {
            continue;
        }
        let nested = document.parent(*root).is_some_and(|parent| {
            let mut current = Some(parent);
            while let Some(node) = current {
                if roots.contains(&node) {
                    return true;
                }
                current = document.parent(node);
            }
            false
        });
        if !nested {
            restyle_subtree_with(document, &user_agent, author, styles, *root);
        }
    }
}

fn walk(
    document: &Document,
    node: NodeId,
    parent: &ComputedStyle,
    user_agent: &StyleSheet,
    author: &StyleSheet,
    styles: &mut [ComputedStyle],
) {
    let style = match &document.node(node).data {
        NodeData::Element { .. } => compute_element(document, node, parent, user_agent, author),
        NodeData::Text { .. } => {
            let mut style = parent.clone();
            style.display = Display::Inline;
            style
        }
        _ => {
            let mut style = parent.clone();
            style.display = Display::None;
            style
        }
    };
    styles[node] = style.clone();
    for child in document.children(node) {
        walk(document, *child, &style, user_agent, author, styles);
    }
}

fn compute_element(
    document: &Document,
    node: NodeId,
    parent: &ComputedStyle,
    user_agent: &StyleSheet,
    author: &StyleSheet,
) -> ComputedStyle {
    let mut style = ComputedStyle::initial();
    style.color = parent.color;
    style.font_size = parent.font_size;
    style.bold = parent.bold;
    style.white_space = parent.white_space;
    style.text_align = parent.text_align;

    let parent_font_size = parent.font_size;
    let mut candidates: Vec<(CascadeKey, Declaration)> = Vec::new();
    collect_sheet(document, node, user_agent, 0, &mut candidates);
    collect_sheet(document, node, author, 1, &mut candidates);
    if let Some(inline) = document.attribute(node, "style") {
        for (index, declaration) in parse_declarations(inline).into_iter().enumerate() {
            candidates.push((
                CascadeKey {
                    important: declaration.important,
                    origin: 2,
                    specificity: Specificity::default(),
                    order: index,
                },
                declaration,
            ));
        }
    }
    candidates.sort_by_key(|left| left.0);
    for (_, declaration) in &candidates {
        apply_declaration(&mut style, declaration, parent_font_size);
    }

    apply_presentational_hints(document, node, &mut style);
    style
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CascadeKey {
    important: bool,
    origin: u8,
    specificity: Specificity,
    order: usize,
}

fn collect_sheet(
    document: &Document,
    node: NodeId,
    sheet: &StyleSheet,
    origin: u8,
    out: &mut Vec<(CascadeKey, Declaration)>,
) {
    for (rule_index, rule) in sheet.rules.iter().enumerate() {
        for selector in &rule.selectors {
            if !matches_selector(document, node, selector) {
                continue;
            }
            for (declaration_index, declaration) in rule.declarations.iter().enumerate() {
                out.push((
                    CascadeKey {
                        important: declaration.important,
                        origin,
                        specificity: selector.specificity,
                        order: rule_index * 32 + declaration_index,
                    },
                    declaration.clone(),
                ));
            }
        }
    }
}

fn apply_presentational_hints(document: &Document, node: NodeId, style: &mut ComputedStyle) {
    if document.tag_name(node) != Some("img") {
        return;
    }
    if style.width.is_auto() {
        if let Some(width) = document
            .attribute(node, "width")
            .and_then(parse_pixel_attribute)
        {
            style.width = Length::Px(width);
        }
    }
    if style.height.is_auto() {
        if let Some(height) = document
            .attribute(node, "height")
            .and_then(parse_pixel_attribute)
        {
            style.height = Length::Px(height);
        }
    }
}

fn parse_pixel_attribute(value: &str) -> Option<f32> {
    let trimmed = value.trim().trim_end_matches("px");
    trimmed.parse::<f32>().ok().filter(|number| *number >= 0.0)
}

fn apply_declaration(style: &mut ComputedStyle, declaration: &Declaration, parent_font_size: f32) {
    let values = &declaration.values;
    match declaration.property.as_str() {
        "display" => {
            if let Some(ident) = values.first().and_then(ValueComponent::as_ident) {
                style.display = match ident.to_ascii_lowercase().as_str() {
                    "block" | "list-item" => Display::Block,
                    "flex" | "inline-flex" => Display::Flex,
                    "table" | "inline-table" => Display::Table,
                    "table-row" => Display::TableRow,
                    "table-cell" => Display::TableCell,
                    "inline-block" => Display::InlineBlock,
                    "none" => Display::None,
                    _ => Display::Inline,
                };
            }
        }
        "color" => {
            if let Some(color) = values.iter().find_map(parse_color) {
                style.color = color;
            }
        }
        "background" | "background-color" => {
            if let Some(color) = values.iter().find_map(parse_color) {
                style.background_color = color;
            }
        }
        "font-size" => {
            if let Some(length) = values.first().and_then(parse_length) {
                style.font_size = match length {
                    Length::Px(value) => value,
                    Length::Em(value) => value * parent_font_size,
                    Length::Percent(value) => value / 100.0 * parent_font_size,
                    Length::Auto => parent_font_size,
                }
                .max(1.0);
            }
        }
        "font-weight" => {
            if let Some(value) = values.first() {
                match value {
                    ValueComponent::Ident(name) => {
                        style.bold = name.eq_ignore_ascii_case("bold")
                            || name.eq_ignore_ascii_case("bolder");
                    }
                    ValueComponent::Number(number) => style.bold = *number >= 600.0,
                    _ => {}
                }
            }
        }
        "text-decoration" | "text-decoration-line" => {
            for value in values {
                if let Some(ident) = value.as_ident() {
                    if ident.eq_ignore_ascii_case("underline") {
                        style.underline = true;
                    }
                }
            }
        }
        "white-space" => {
            if let Some(ident) = values.first().and_then(ValueComponent::as_ident) {
                style.white_space = match ident.to_ascii_lowercase().as_str() {
                    "pre" | "pre-wrap" | "break-spaces" => WhiteSpace::Pre,
                    "nowrap" | "pre-line" => WhiteSpace::NoWrap,
                    _ => WhiteSpace::Normal,
                };
            }
        }
        "text-align" => {
            if let Some(ident) = values.first().and_then(ValueComponent::as_ident) {
                style.text_align = match ident.to_ascii_lowercase().as_str() {
                    "center" => TextAlign::Center,
                    "right" | "end" => TextAlign::Right,
                    _ => TextAlign::Left,
                };
            }
        }
        "position" => {
            if let Some(ident) = values.first().and_then(ValueComponent::as_ident) {
                style.position = match ident.to_ascii_lowercase().as_str() {
                    "relative" => Position::Relative,
                    "absolute" | "fixed" => Position::Absolute,
                    _ => Position::Static,
                };
            }
        }
        "float" => {
            if let Some(ident) = values.first().and_then(ValueComponent::as_ident) {
                style.float = match ident.to_ascii_lowercase().as_str() {
                    "left" => Float::Left,
                    "right" => Float::Right,
                    _ => Float::None,
                };
            }
        }
        "top" => set_edge(&mut style.inset.top, values),
        "right" => set_edge(&mut style.inset.right, values),
        "bottom" => set_edge(&mut style.inset.bottom, values),
        "left" => set_edge(&mut style.inset.left, values),
        "inset" => {
            if let Some(edges) = parse_edges(values) {
                style.inset = edges;
            }
        }
        "margin" => {
            if let Some(edges) = parse_edges(values) {
                style.margin = edges;
            }
        }
        "margin-top" => set_edge(&mut style.margin.top, values),
        "margin-right" => set_edge(&mut style.margin.right, values),
        "margin-bottom" => set_edge(&mut style.margin.bottom, values),
        "margin-left" => set_edge(&mut style.margin.left, values),
        "padding" => {
            if let Some(edges) = parse_edges(values) {
                style.padding = edges;
            }
        }
        "padding-top" => set_edge(&mut style.padding.top, values),
        "padding-right" => set_edge(&mut style.padding.right, values),
        "padding-bottom" => set_edge(&mut style.padding.bottom, values),
        "padding-left" => set_edge(&mut style.padding.left, values),
        "border" => apply_border_shorthand(style, values),
        "border-width" => {
            if let Some(edges) = parse_edges(values) {
                style.border_width = Edges {
                    top: edge_to_px(edges.top),
                    right: edge_to_px(edges.right),
                    bottom: edge_to_px(edges.bottom),
                    left: edge_to_px(edges.left),
                };
            }
        }
        "border-color" => {
            if let Some(color) = values.iter().find_map(parse_color) {
                style.border_color = color;
            }
        }
        "border-style" => {
            if let Some(edges) = parse_border_styles(values) {
                style.border_style = edges;
            }
        }
        "border-top-style" => set_border_style(&mut style.border_style.top, values),
        "border-right-style" => set_border_style(&mut style.border_style.right, values),
        "border-bottom-style" => set_border_style(&mut style.border_style.bottom, values),
        "border-left-style" => set_border_style(&mut style.border_style.left, values),
        "width" => {
            if let Some(length) = values.first().and_then(parse_length) {
                style.width = length;
            }
        }
        "height" => {
            if let Some(length) = values.first().and_then(parse_length) {
                style.height = length;
            }
        }
        "flex-direction" => {
            if let Some(ident) = values.first().and_then(ValueComponent::as_ident) {
                style.flex_direction = match ident.to_ascii_lowercase().as_str() {
                    "column" | "column-reverse" => FlexDirection::Column,
                    _ => FlexDirection::Row,
                };
            }
        }
        "justify-content" => {
            if let Some(ident) = values.first().and_then(ValueComponent::as_ident) {
                style.justify_content = match ident.to_ascii_lowercase().as_str() {
                    "center" => JustifyContent::Center,
                    "flex-end" | "end" | "right" => JustifyContent::FlexEnd,
                    "space-between" => JustifyContent::SpaceBetween,
                    "space-around" | "space-evenly" => JustifyContent::SpaceAround,
                    _ => JustifyContent::FlexStart,
                };
            }
        }
        "align-items" => {
            if let Some(ident) = values.first().and_then(ValueComponent::as_ident) {
                style.align_items = match ident.to_ascii_lowercase().as_str() {
                    "flex-start" | "start" => AlignItems::FlexStart,
                    "center" => AlignItems::Center,
                    "flex-end" | "end" => AlignItems::FlexEnd,
                    _ => AlignItems::Stretch,
                };
            }
        }
        "flex-grow" => {
            if let Some(number) = values.first().and_then(as_number) {
                style.flex_grow = number.max(0.0);
            }
        }
        "flex-shrink" => {
            if let Some(number) = values.first().and_then(as_number) {
                style.flex_shrink = number.max(0.0);
            }
        }
        "flex-basis" => {
            if let Some(length) = values.first().and_then(parse_length) {
                style.flex_basis = length;
            }
        }
        "flex" => apply_flex_shorthand(style, values),
        "opacity" => {
            if let Some(number) = values.first().and_then(as_number) {
                style.opacity = number.clamp(0.0, 1.0);
            }
        }
        "transform" => style.transform = parse_transform(values),
        _ => {}
    }
}

fn as_number(value: &ValueComponent) -> Option<f32> {
    match value {
        ValueComponent::Number(number) => Some(*number as f32),
        _ => None,
    }
}

fn apply_flex_shorthand(style: &mut ComputedStyle, values: &[ValueComponent]) {
    if let Some(ident) = values.first().and_then(ValueComponent::as_ident) {
        match ident.to_ascii_lowercase().as_str() {
            "none" => {
                style.flex_grow = 0.0;
                style.flex_shrink = 0.0;
                style.flex_basis = Length::Auto;
            }
            "auto" => {
                style.flex_grow = 1.0;
                style.flex_shrink = 1.0;
                style.flex_basis = Length::Auto;
            }
            "initial" => {
                style.flex_grow = 0.0;
                style.flex_shrink = 1.0;
                style.flex_basis = Length::Auto;
            }
            _ => {}
        }
        return;
    }
    let mut numbers = Vec::new();
    let mut basis = None;
    for value in values {
        if let Some(number) = as_number(value) {
            numbers.push(number);
        } else if let Some(length) = parse_length(value) {
            basis = Some(length);
        }
    }
    if let Some(grow) = numbers.first() {
        style.flex_grow = (*grow).max(0.0);
    }
    style.flex_shrink = numbers.get(1).map(|number| number.max(0.0)).unwrap_or(1.0);
    style.flex_basis = match basis {
        Some(length) => length,
        // A bare `flex: <number>` uses a zero basis, matching the common
        // `flex: 1` idiom.
        None if numbers.len() == 1 => Length::Px(0.0),
        None => Length::Auto,
    };
}

/// Parses the translate/scale subset of `transform`. Percentages and the
/// matrix/rotate/skew forms are ignored.
fn parse_transform(values: &[ValueComponent]) -> Transform2D {
    let mut transform = Transform2D::identity();
    for value in values {
        let ValueComponent::Function(name, arguments) = value else {
            continue;
        };
        match name.to_ascii_lowercase().as_str() {
            "translate" => {
                transform.translate_x = length_argument(arguments.first()).unwrap_or(0.0);
                transform.translate_y = length_argument(arguments.get(1)).unwrap_or(0.0);
            }
            "translatex" => {
                transform.translate_x = length_argument(arguments.first()).unwrap_or(0.0);
            }
            "translatey" => {
                transform.translate_y = length_argument(arguments.first()).unwrap_or(0.0);
            }
            "scale" => {
                let x = as_number(arguments.first().unwrap_or(&ValueComponent::Number(1.0)))
                    .unwrap_or(1.0);
                let y = arguments.get(1).and_then(as_number).unwrap_or(x);
                transform.scale_x = x;
                transform.scale_y = y;
            }
            "scalex" => {
                transform.scale_x = arguments.first().and_then(as_number).unwrap_or(1.0);
            }
            "scaley" => {
                transform.scale_y = arguments.first().and_then(as_number).unwrap_or(1.0);
            }
            _ => {}
        }
    }
    transform
}

fn length_argument(value: Option<&ValueComponent>) -> Option<f32> {
    let length = parse_length(value?)?;
    match length {
        Length::Px(px) => Some(px),
        Length::Em(em) => Some(em * ComputedStyle::DEFAULT_FONT_SIZE),
        // Percentage translations need the border box size, which is not
        // available during the cascade; they are treated as zero.
        Length::Percent(_) | Length::Auto => None,
    }
}

fn set_edge(target: &mut Length, values: &[ValueComponent]) {
    if let Some(length) = values.first().and_then(parse_length) {
        *target = length;
    }
}

fn edge_to_px(length: Length) -> f32 {
    match length {
        Length::Px(value) => value,
        Length::Em(value) => value * ComputedStyle::DEFAULT_FONT_SIZE,
        Length::Percent(value) => value / 100.0 * ComputedStyle::DEFAULT_FONT_SIZE,
        Length::Auto => 0.0,
    }
}

fn set_border_style(target: &mut BorderStyle, values: &[ValueComponent]) {
    if let Some(style) = values.first().and_then(parse_border_style) {
        *target = style;
    }
}

fn parse_border_style(value: &ValueComponent) -> Option<BorderStyle> {
    let ident = value.as_ident()?;
    Some(match ident.to_ascii_lowercase().as_str() {
        "none" => BorderStyle::None,
        "hidden" => BorderStyle::Hidden,
        "solid" => BorderStyle::Solid,
        "dashed" => BorderStyle::Dashed,
        "dotted" => BorderStyle::Dotted,
        "double" => BorderStyle::Double,
        _ => return None,
    })
}

fn parse_border_styles(values: &[ValueComponent]) -> Option<Edges<BorderStyle>> {
    let styles: Vec<BorderStyle> = values.iter().filter_map(parse_border_style).collect();
    match styles.len() {
        1 => Some(Edges::all(styles[0])),
        2 => Some(Edges {
            top: styles[0],
            right: styles[1],
            bottom: styles[0],
            left: styles[1],
        }),
        3 => Some(Edges {
            top: styles[0],
            right: styles[1],
            bottom: styles[2],
            left: styles[1],
        }),
        4 => Some(Edges {
            top: styles[0],
            right: styles[1],
            bottom: styles[2],
            left: styles[3],
        }),
        _ => None,
    }
}

fn apply_border_shorthand(style: &mut ComputedStyle, values: &[ValueComponent]) {
    let mut width = None;
    let mut color = None;
    let mut border_style = None;
    for value in values {
        if let Some(ident) = value.as_ident() {
            match ident.to_ascii_lowercase().as_str() {
                "thin" => width = Some(1.0),
                "medium" => width = Some(3.0),
                "thick" => width = Some(5.0),
                _ => {}
            }
        }
        if let Some(parsed) = parse_border_style(value) {
            border_style = Some(parsed);
        }
        if let Some(length) = parse_length(value) {
            if !length.is_auto() {
                width = Some(edge_to_px(length));
            }
        }
        if let Some(parsed) = parse_color(value) {
            color = Some(parsed);
        }
    }
    // Per CSS, the shorthand resets omitted sub-properties: a missing style
    // keyword means `none`, and a missing width means `medium` (3px).
    style.border_width = Edges::all(width.unwrap_or(3.0));
    style.border_style = Edges::all(border_style.unwrap_or(BorderStyle::None));
    if let Some(color) = color {
        style.border_color = color;
    }
}

fn parse_edges(values: &[ValueComponent]) -> Option<Edges<Length>> {
    let lengths: Vec<Length> = values.iter().filter_map(parse_length).collect();
    match lengths.len() {
        1 => Some(Edges::all(lengths[0])),
        2 => Some(Edges {
            top: lengths[0],
            right: lengths[1],
            bottom: lengths[0],
            left: lengths[1],
        }),
        3 => Some(Edges {
            top: lengths[0],
            right: lengths[1],
            bottom: lengths[2],
            left: lengths[1],
        }),
        4 => Some(Edges {
            top: lengths[0],
            right: lengths[1],
            bottom: lengths[2],
            left: lengths[3],
        }),
        _ => None,
    }
}

pub fn parse_length(value: &ValueComponent) -> Option<Length> {
    match value {
        ValueComponent::Ident(ident) if ident.eq_ignore_ascii_case("auto") => Some(Length::Auto),
        ValueComponent::Dimension(number, unit) => {
            let unit = unit.to_ascii_lowercase();
            match unit.as_str() {
                "px" => Some(Length::Px(*number as f32)),
                "em" | "rem" => Some(Length::Em(*number as f32)),
                "pt" => Some(Length::Px(*number as f32 * 4.0 / 3.0)),
                "%" => Some(Length::Percent(*number as f32)),
                _ => None,
            }
        }
        ValueComponent::Percentage(number) => Some(Length::Percent(*number as f32)),
        ValueComponent::Number(number) => Some(Length::Px(*number as f32)),
        _ => None,
    }
}

pub fn parse_color(value: &ValueComponent) -> Option<Color> {
    match value {
        ValueComponent::Hash(hex) => parse_hex_color(hex),
        ValueComponent::Ident(name) => named_color(name),
        ValueComponent::Function(name, arguments)
            if name.eq_ignore_ascii_case("rgb") || name.eq_ignore_ascii_case("rgba") =>
        {
            let mut channels = Vec::new();
            for argument in arguments {
                match argument {
                    ValueComponent::Number(number) => channels.push(*number),
                    ValueComponent::Percentage(percent) => channels.push(percent * 2.55),
                    _ => {}
                }
            }
            if channels.len() >= 3 {
                let alpha = if channels.len() >= 4 {
                    (channels[3] * 255.0).clamp(0.0, 255.0) as u8
                } else {
                    255
                };
                Some(Color {
                    r: channels[0].clamp(0.0, 255.0) as u8,
                    g: channels[1].clamp(0.0, 255.0) as u8,
                    b: channels[2].clamp(0.0, 255.0) as u8,
                    a: alpha,
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

fn parse_hex_color(hex: &str) -> Option<Color> {
    let digits = hex.trim_start_matches('#');
    let expand = |character: char| -> Option<u8> {
        let value = character.to_digit(16)? as u8;
        Some(value * 17)
    };
    let parse_pair = |slice: &str| -> Option<u8> { u8::from_str_radix(slice, 16).ok() };
    match digits.len() {
        3 => {
            let mut chars = digits.chars();
            Some(Color {
                r: expand(chars.next()?)?,
                g: expand(chars.next()?)?,
                b: expand(chars.next()?)?,
                a: 255,
            })
        }
        4 => {
            let mut chars = digits.chars();
            Some(Color {
                r: expand(chars.next()?)?,
                g: expand(chars.next()?)?,
                b: expand(chars.next()?)?,
                a: expand(chars.next()?)?,
            })
        }
        6 => Some(Color {
            r: parse_pair(&digits[0..2])?,
            g: parse_pair(&digits[2..4])?,
            b: parse_pair(&digits[4..6])?,
            a: 255,
        }),
        8 => Some(Color {
            r: parse_pair(&digits[0..2])?,
            g: parse_pair(&digits[2..4])?,
            b: parse_pair(&digits[4..6])?,
            a: parse_pair(&digits[6..8])?,
        }),
        _ => None,
    }
}

fn named_color(name: &str) -> Option<Color> {
    let color = match name.to_ascii_lowercase().as_str() {
        "black" => Color::rgb(0, 0, 0),
        "white" => Color::rgb(255, 255, 255),
        "red" => Color::rgb(255, 0, 0),
        "green" => Color::rgb(0, 128, 0),
        "blue" => Color::rgb(0, 0, 255),
        "yellow" => Color::rgb(255, 255, 0),
        "orange" => Color::rgb(255, 165, 0),
        "purple" => Color::rgb(128, 0, 128),
        "gray" | "grey" => Color::rgb(128, 128, 128),
        "silver" => Color::rgb(192, 192, 192),
        "maroon" => Color::rgb(128, 0, 0),
        "olive" => Color::rgb(128, 128, 0),
        "lime" => Color::rgb(0, 255, 0),
        "aqua" | "cyan" => Color::rgb(0, 255, 255),
        "teal" => Color::rgb(0, 128, 128),
        "navy" => Color::rgb(0, 0, 128),
        "fuchsia" | "magenta" => Color::rgb(255, 0, 255),
        "transparent" => Color::TRANSPARENT,
        _ => return None,
    };
    Some(color)
}

/// Matches a complex selector against an element, walking combinators from
/// right to left.
pub fn matches_selector(document: &Document, node: NodeId, selector: &Selector) -> bool {
    if !matches!(&document.node(node).data, NodeData::Element { .. }) {
        return false;
    }
    if selector.compounds.is_empty() {
        return false;
    }
    let mut index = selector.compounds.len() - 1;
    let mut current = node;
    if !matches_compound(document, current, &selector.compounds[index]) {
        return false;
    }
    while index > 0 {
        match &selector.combinators[index - 1] {
            Combinator::Child => {
                let Some(parent) = document.parent(current) else {
                    return false;
                };
                if !matches_compound(document, parent, &selector.compounds[index - 1]) {
                    return false;
                }
                current = parent;
            }
            Combinator::Descendant => {
                let mut ancestor = document.parent(current);
                let mut found = None;
                while let Some(candidate) = ancestor {
                    if matches_compound(document, candidate, &selector.compounds[index - 1]) {
                        found = Some(candidate);
                        break;
                    }
                    ancestor = document.parent(candidate);
                }
                match found {
                    Some(candidate) => current = candidate,
                    None => return false,
                }
            }
        }
        index -= 1;
    }
    true
}

fn matches_compound(
    document: &Document,
    node: NodeId,
    compound: &vhe_css::CompoundSelector,
) -> bool {
    let Some(tag_name) = document.tag_name(node) else {
        return false;
    };
    if let Some(expected) = &compound.tag {
        if !tag_name.eq_ignore_ascii_case(expected) {
            return false;
        }
    }
    if let Some(id) = &compound.id {
        if document.attribute(node, "id") != Some(id.as_str()) {
            return false;
        }
    }
    for class in &compound.classes {
        let has_class = document
            .attribute(node, "class")
            .map(|value| value.split_whitespace().any(|token| token == class))
            .unwrap_or(false);
        if !has_class {
            return false;
        }
    }
    for attribute in &compound.attributes {
        let Some(value) = document.attribute(node, &attribute.name) else {
            return false;
        };
        if let (Some(operator), Some(expected)) = (&attribute.operator, &attribute.value) {
            match operator.as_str() {
                "=" => {
                    if value != expected {
                        return false;
                    }
                }
                "~=" => {
                    if !value.split_whitespace().any(|token| token == expected) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use vhe_html::parse;

    const PAGE: &str = r#"
        <html><head><style>
            body { color: #112233; font-size: 20px; }
            .card { padding: 4px 8px; background: #eeeeee; }
            .card > p.em { margin: 2px 0; color: #ff0000 !important; }
            p { color: #0000ff; }
            #title { font-size: 2em; }
        </style></head>
        <body>
            <div class="card"><p class="em" style="color: #00ff00">Hi</p></div>
            <h1 id="title">Title</h1>
            <span>inline</span>
            <img src="x.png" width="40" height="20">
        </body></html>
    "#;

    fn setup() -> (Document, Vec<ComputedStyle>, StyleSheet) {
        let document = parse(PAGE);
        let style_text = document
            .find_elements("style")
            .into_iter()
            .map(|node| document.text_content(node))
            .collect::<Vec<_>>()
            .join("\n");
        let author = parse_stylesheet(&style_text);
        let styles = compute_styles(&document, &author);
        (document, styles, author)
    }

    #[test]
    fn applies_ua_defaults_and_author_rules() {
        let (document, styles, _) = setup();
        let body = document.find_elements("body")[0];
        assert_eq!(styles[body].display, Display::Block);
        assert_eq!(styles[body].color, Color::rgb(0x11, 0x22, 0x33));
        assert_eq!(styles[body].font_size, 20.0);
        let div = document.find_elements("div")[0];
        assert_eq!(styles[div].display, Display::Block);
        assert_eq!(styles[div].background_color, Color::rgb(0xee, 0xee, 0xee));
        assert_eq!(styles[div].padding.top, Length::Px(4.0));
        assert_eq!(styles[div].padding.left, Length::Px(8.0));
    }

    #[test]
    fn important_author_beats_inline_style() {
        let (document, styles, _) = setup();
        let paragraph = document
            .find(|node| matches!(&node.data, NodeData::Element { attributes, .. }
                if attributes.iter().any(|attribute| attribute.name == "class" && attribute.value == "em")))
            .unwrap();
        assert_eq!(styles[paragraph].color, Color::rgb(255, 0, 0));
        assert_eq!(styles[paragraph].margin.top, Length::Px(2.0));
        assert_eq!(styles[paragraph].margin.left, Length::Px(0.0));
    }

    #[test]
    fn inherits_font_size_and_resolves_em() {
        let (document, styles, _) = setup();
        let heading = document.get_element_by_id("title").unwrap();
        assert_eq!(styles[heading].font_size, 40.0);
        assert!(styles[heading].bold);
        let text = document.children(heading)[0];
        assert_eq!(styles[text].font_size, 40.0);
        assert_eq!(styles[text].color, Color::rgb(0x11, 0x22, 0x33));
    }

    #[test]
    fn applies_presentational_img_size_hints() {
        let (document, styles, _) = setup();
        let image = document.find_elements("img")[0];
        assert_eq!(styles[image].width, Length::Px(40.0));
        assert_eq!(styles[image].height, Length::Px(20.0));
        assert_eq!(styles[image].display, Display::InlineBlock);
    }

    #[test]
    fn parses_colors_and_lengths() {
        assert_eq!(
            parse_color(&ValueComponent::Hash("abc".to_owned())),
            Some(Color::rgb(0xaa, 0xbb, 0xcc))
        );
        assert_eq!(
            parse_color(&ValueComponent::Ident("red".to_owned())),
            Some(Color::rgb(255, 0, 0))
        );
        assert_eq!(
            parse_color(&ValueComponent::Function(
                "rgb".to_owned(),
                vec![
                    ValueComponent::Number(16.0),
                    ValueComponent::Number(32.0),
                    ValueComponent::Number(48.0)
                ]
            )),
            Some(Color::rgb(16, 32, 48))
        );
        assert_eq!(
            parse_length(&ValueComponent::Dimension(2.5, "em".to_owned())),
            Some(Length::Em(2.5))
        );
        assert_eq!(
            parse_length(&ValueComponent::Percentage(50.0)),
            Some(Length::Percent(50.0))
        );
        assert_eq!(
            parse_length(&ValueComponent::Ident("auto".to_owned())),
            Some(Length::Auto)
        );
    }

    #[test]
    fn text_nodes_inherit_parent_visual_style() {
        let (document, styles, _) = setup();
        let span = document.find_elements("span")[0];
        let text = document.children(span)[0];
        assert_eq!(styles[text].color, styles[span].color);
        assert_eq!(styles[text].font_size, styles[span].font_size);
        assert_eq!(styles[text].display, Display::Inline);
    }

    #[test]
    fn parses_position_float_inset_and_border_style() {
        let page = r#"
            <html><head><style>
                .rel { position: relative; top: 5px; left: 10%; float: right; border: 2px dashed #112233; }
                .abs { position: absolute; right: 4px; bottom: 6px; border-style: dotted double none; }
                .plain { border: 1px #ff0000; }
            </style></head>
            <body><div class="rel"></div><div class="abs"></div><div class="plain"></div></body></html>
        "#;
        let document = parse(page);
        let style_text = document
            .find_elements("style")
            .into_iter()
            .map(|node| document.text_content(node))
            .collect::<Vec<_>>()
            .join("\n");
        let author = parse_stylesheet(&style_text);
        let styles = compute_styles(&document, &author);
        let by_class = |class: &str| {
            document
                .find(|node| {
                    matches!(&node.data, NodeData::Element { attributes, .. }
                        if attributes.iter().any(|attribute| attribute.name == "class" && attribute.value == class))
                })
                .unwrap()
        };

        let rel = by_class("rel");
        assert_eq!(styles[rel].position, Position::Relative);
        assert_eq!(styles[rel].float, Float::Right);
        assert_eq!(styles[rel].inset.top, Length::Px(5.0));
        assert_eq!(styles[rel].inset.left, Length::Percent(10.0));
        assert_eq!(styles[rel].border_style.top, BorderStyle::Dashed);
        assert_eq!(styles[rel].border_px().top, 2.0);

        let abs = by_class("abs");
        assert_eq!(styles[abs].position, Position::Absolute);
        assert_eq!(styles[abs].inset.right, Length::Px(4.0));
        assert_eq!(styles[abs].inset.bottom, Length::Px(6.0));
        assert_eq!(styles[abs].border_style.top, BorderStyle::Dotted);
        assert_eq!(styles[abs].border_style.right, BorderStyle::Double);
        assert_eq!(styles[abs].border_style.bottom, BorderStyle::None);
        assert_eq!(styles[abs].border_style.left, BorderStyle::Double);

        // A border shorthand without a style keyword resets the style to none,
        // so the used border width is zero.
        let plain = by_class("plain");
        assert_eq!(styles[plain].border_style.top, BorderStyle::None);
        assert_eq!(styles[plain].border_px().top, 0.0);
        assert_eq!(styles[plain].border_width.top, 1.0);
    }
}
