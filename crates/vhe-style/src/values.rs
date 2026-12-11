//! Values produced by the cascade and consumed by layout and paint.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Length {
    #[default]
    Auto,
    Px(f32),
    Em(f32),
    Percent(f32),
}

impl Length {
    pub fn zero() -> Self {
        Length::Px(0.0)
    }

    /// Resolves against a containing block size (for percentages) and the
    /// element font size (for `em`). `auto` resolves to 0 here; layout
    /// replaces it with the shrink-to-fit or fill-available size.
    pub fn resolve(self, containing: f32, font_size: f32) -> f32 {
        match self {
            Length::Auto => 0.0,
            Length::Px(value) => value,
            Length::Em(value) => value * font_size,
            Length::Percent(value) => value / 100.0 * containing,
        }
    }

    pub fn is_auto(self) -> bool {
        matches!(self, Length::Auto)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const BLACK: Color = Color {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };
    pub const WHITE: Color = Color {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    pub const TRANSPARENT: Color = Color {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub fn is_transparent(self) -> bool {
        self.a == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Edges<T> {
    pub top: T,
    pub right: T,
    pub bottom: T,
    pub left: T,
}

impl<T: Copy> Edges<T> {
    pub fn all(value: T) -> Self {
        Self {
            top: value,
            right: value,
            bottom: value,
            left: value,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    Inline,
    Block,
    InlineBlock,
    /// Block-level flex container. `inline-flex` is mapped here as well.
    Flex,
    /// Table wrapper box; its rows are laid out by the table algorithm.
    Table,
    TableRow,
    TableCell,
    None,
}

impl Display {
    /// Whether the value participates in block-level flow (and therefore
    /// terminates an inline run and may collapse margins).
    pub fn is_block_level(self) -> bool {
        matches!(
            self,
            Display::Block
                | Display::Flex
                | Display::Table
                | Display::TableRow
                | Display::TableCell
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhiteSpace {
    Normal,
    Pre,
    NoWrap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

/// `flex-direction`. The `*-reverse` keywords are mapped onto their forward
/// counterparts because reversed ordering is not implemented yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FlexDirection {
    #[default]
    Row,
    Column,
}

/// `justify-content` along the main axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JustifyContent {
    #[default]
    FlexStart,
    Center,
    FlexEnd,
    SpaceBetween,
    SpaceAround,
}

/// `align-items` across the cross axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlignItems {
    FlexStart,
    Center,
    FlexEnd,
    /// Default per CSS; auto-sized items stretch to the line cross size.
    #[default]
    Stretch,
}

/// Minimal 2D transform: independent translate and scale. Rotation, skew and
/// matrices are not represented.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform2D {
    pub translate_x: f32,
    pub translate_y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
}

impl Default for Transform2D {
    fn default() -> Self {
        Self::identity()
    }
}

impl Transform2D {
    pub const fn identity() -> Self {
        Self {
            translate_x: 0.0,
            translate_y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
        }
    }

    pub fn is_identity(self) -> bool {
        self.translate_x == 0.0
            && self.translate_y == 0.0
            && self.scale_x == 1.0
            && self.scale_y == 1.0
    }
}

/// `position` property. `fixed` is mapped to `static` by the cascade because
/// fixed positioning needs a viewport-anchored scrolling model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Position {
    #[default]
    Static,
    Relative,
    Absolute,
}

/// `float` property. Only block-level floats are honoured by layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Float {
    #[default]
    None,
    Left,
    Right,
}

/// `border-*-style` values. `Hidden` behaves like `None` for painting and for
/// used border width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BorderStyle {
    #[default]
    None,
    Hidden,
    Solid,
    Dashed,
    Dotted,
    Double,
}

impl BorderStyle {
    /// A border with this style contributes no used width and is not painted.
    pub fn is_none(self) -> bool {
        matches!(self, BorderStyle::None | BorderStyle::Hidden)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComputedStyle {
    pub display: Display,
    pub color: Color,
    pub background_color: Color,
    pub font_size: f32,
    pub bold: bool,
    pub underline: bool,
    pub white_space: WhiteSpace,
    pub text_align: TextAlign,
    pub margin: Edges<Length>,
    pub padding: Edges<Length>,
    pub border_width: Edges<f32>,
    pub border_style: Edges<BorderStyle>,
    pub border_color: Color,
    pub position: Position,
    pub inset: Edges<Length>,
    pub float: Float,
    pub width: Length,
    pub height: Length,
    // Flex container properties.
    pub flex_direction: FlexDirection,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    // Flex item properties.
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: Length,
    // Visual effects.
    /// `opacity`, clamped to `0..=1`. Applied to painting only.
    pub opacity: f32,
    /// `transform` in its minimal translate/scale form. Applied to painting
    /// only; it never affects layout geometry.
    pub transform: Transform2D,
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self::initial()
    }
}

impl ComputedStyle {
    pub const DEFAULT_FONT_SIZE: f32 = 16.0;

    pub fn initial() -> Self {
        Self {
            display: Display::Inline,
            color: Color::BLACK,
            background_color: Color::TRANSPARENT,
            font_size: Self::DEFAULT_FONT_SIZE,
            bold: false,
            underline: false,
            white_space: WhiteSpace::Normal,
            text_align: TextAlign::Left,
            margin: Edges::all(Length::zero()),
            padding: Edges::all(Length::zero()),
            border_width: Edges::all(0.0),
            border_style: Edges::all(BorderStyle::None),
            border_color: Color::BLACK,
            position: Position::Static,
            inset: Edges::all(Length::Auto),
            float: Float::None,
            width: Length::Auto,
            height: Length::Auto,
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::FlexStart,
            align_items: AlignItems::Stretch,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Length::Auto,
            opacity: 1.0,
            transform: Transform2D::identity(),
        }
    }

    /// Used border widths: a side whose `border-style` is `none`/`hidden`
    /// computes to zero width even when `border-width` asks for more.
    pub fn border_px(&self) -> Edges<f32> {
        let zeroed = |style: BorderStyle, width: f32| {
            if style.is_none() { 0.0 } else { width.max(0.0) }
        };
        Edges {
            top: zeroed(self.border_style.top, self.border_width.top),
            right: zeroed(self.border_style.right, self.border_width.right),
            bottom: zeroed(self.border_style.bottom, self.border_width.bottom),
            left: zeroed(self.border_style.left, self.border_width.left),
        }
    }
}
