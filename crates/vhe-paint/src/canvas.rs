//! CPU raster backend used by the Phase 1 test harness.
//!
//! This is a host-side RGB framebuffer that consumes the paint display list.
//! It deliberately has no GPU, compositor or OS surface integration; those
//! arrive in later phases. See `COMPATIBILITY.md`.

use vhe_layout::Rect;
use vhe_style::Color;
use vhe_text::{FontMetrics, GLYPH_HEIGHT, glyph};

use crate::commands::PaintCommand;

/// RGB888 software canvas initialised to opaque white.
#[derive(Clone, Debug)]
pub struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    font: Option<vhe_text::Font>,
    /// Integer clipping rectangle used by damage-based repainting.
    clip: Option<[i32; 4]>,
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let pixels = vec![255u8; (width as usize) * (height as usize) * 3];
        Self {
            width,
            height,
            pixels,
            font: None,
            clip: None,
        }
    }

    /// Installs a TrueType/OpenType font used by [`Canvas::draw_text`].
    pub fn set_font(&mut self, font: vhe_text::Font) {
        self.font = Some(font);
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Returns the RGB triplet at `(x, y)` or `None` when out of bounds.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 3]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let offset = ((y as usize) * (self.width as usize) + (x as usize)) * 3;
        Some([
            self.pixels[offset],
            self.pixels[offset + 1],
            self.pixels[offset + 2],
        ])
    }

    /// Restricts all subsequent drawing to `clip` until cleared.
    ///
    /// The rectangle is snapped outwards to whole pixels so partially covered
    /// pixels are still painted.
    pub fn set_clip(&mut self, clip: Option<Rect>) {
        self.clip = clip.map(|rect| {
            [
                rect.x.floor() as i32,
                rect.y.floor() as i32,
                (rect.x + rect.width).ceil() as i32,
                (rect.y + rect.height).ceil() as i32,
            ]
        });
    }

    /// Overwrites the pixels inside `rect` with an opaque colour, ignoring the
    /// active clip. Used to reset damaged regions before replaying commands.
    pub fn clear_rect(&mut self, rect: Rect, color: Color) {
        let left = rect.x.floor() as i32;
        let top = rect.y.floor() as i32;
        let right = (rect.x + rect.width).ceil() as i32;
        let bottom = (rect.y + rect.height).ceil() as i32;
        for y in top.max(0)..bottom.min(self.height as i32) {
            for x in left.max(0)..right.min(self.width as i32) {
                let offset = ((y as usize) * (self.width as usize) + (x as usize)) * 3;
                self.pixels[offset] = color.r;
                self.pixels[offset + 1] = color.g;
                self.pixels[offset + 2] = color.b;
            }
        }
    }

    fn blend_pixel(&mut self, x: i32, y: i32, color: Color) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        if let Some([left, top, right, bottom]) = self.clip {
            if x < left || y < top || x >= right || y >= bottom {
                return;
            }
        }
        let offset = ((y as usize) * (self.width as usize) + (x as usize)) * 3;
        let alpha = color.a as f32 / 255.0;
        if alpha >= 1.0 {
            self.pixels[offset] = color.r;
            self.pixels[offset + 1] = color.g;
            self.pixels[offset + 2] = color.b;
            return;
        }
        if alpha <= 0.0 {
            return;
        }
        let dst = [
            self.pixels[offset] as f32,
            self.pixels[offset + 1] as f32,
            self.pixels[offset + 2] as f32,
        ];
        let src = [color.r as f32, color.g as f32, color.b as f32];
        for channel in 0..3 {
            let value = src[channel] * alpha + dst[channel] * (1.0 - alpha);
            self.pixels[offset + channel] = value.round().clamp(0.0, 255.0) as u8;
        }
    }

    pub fn fill_rect(&mut self, rect: Rect, color: Color) {
        if rect.is_empty() || color.is_transparent() {
            return;
        }
        let left = rect.x.floor() as i32;
        let top = rect.y.floor() as i32;
        let right = (rect.x + rect.width).ceil() as i32;
        let bottom = (rect.y + rect.height).ceil() as i32;
        for y in top..bottom {
            for x in left..right {
                self.blend_pixel(x, y, color);
            }
        }
    }

    /// Draws one line of text, using the installed TrueType font when present
    /// or falling back to the shared 5x7 bitmap font.
    ///
    /// `baseline` maps to the glyph baseline for TrueType and to the bottom of
    /// the 5x7 cell for the fallback font; `bold` smears each lit pixel one
    /// pixel to the right.
    pub fn draw_text(
        &mut self,
        x: f32,
        baseline: f32,
        text: &str,
        color: Color,
        font_size: f32,
        bold: bool,
    ) {
        if self.font.is_some() {
            self.draw_text_truetype(x, baseline, text, color, font_size, bold);
            return;
        }
        let metrics = FontMetrics::new(font_size.round().max(1.0) as u32);
        let scale = metrics.scale as i32;
        let glyph_height = GLYPH_HEIGHT as i32 * scale;
        let top = baseline.round() as i32 - glyph_height;
        let mut cursor = x.round() as i32;
        for character in text.chars() {
            if character == '\n' {
                break;
            }
            let columns = glyph(character);
            for (column_index, column) in columns.iter().enumerate() {
                for bit in 0..GLYPH_HEIGHT as i32 {
                    if column & (1 << bit) == 0 {
                        continue;
                    }
                    let px = cursor + column_index as i32 * scale;
                    let py = top + bit * scale;
                    for dy in 0..scale {
                        for dx in 0..scale {
                            self.blend_pixel(px + dx, py + dy, color);
                            if bold {
                                self.blend_pixel(px + dx + scale, py + dy, color);
                            }
                        }
                    }
                }
            }
            cursor += metrics.advance() as i32;
        }
    }

    /// Draws a line of text from a TrueType outline font, blending per-pixel
    /// coverage into the framebuffer.
    fn draw_text_truetype(
        &mut self,
        x: f32,
        baseline: f32,
        text: &str,
        color: Color,
        font_size: f32,
        bold: bool,
    ) {
        // Move the font out so `blend_pixel` can borrow `self` mutably.
        let Some(font) = self.font.take() else {
            return;
        };
        let mut pen = x;
        for character in text.chars() {
            if character == '\n' {
                break;
            }
            if let Some(bitmap) = font.rasterize(character, font_size) {
                let px0 = pen.round() as i32 + bitmap.left;
                let py0 = baseline.round() as i32 - bitmap.top;
                for row in 0..bitmap.height {
                    for column in 0..bitmap.width {
                        let coverage = bitmap.coverage
                            [(row as usize) * (bitmap.width as usize) + column as usize];
                        if coverage == 0 {
                            continue;
                        }
                        let alpha = (coverage as u32 * color.a as u32 / 255) as u8;
                        let pixel = Color {
                            r: color.r,
                            g: color.g,
                            b: color.b,
                            a: alpha,
                        };
                        self.blend_pixel(px0 + column as i32, py0 + row as i32, pixel);
                        if bold {
                            self.blend_pixel(px0 + column as i32 + 1, py0 + row as i32, pixel);
                        }
                    }
                }
            }
            pen += font.advance(character, font_size);
        }
        self.font = Some(font);
    }

    /// Renders a grey placeholder box with a darker one pixel frame.
    pub fn draw_image_placeholder(&mut self, rect: Rect) {
        if rect.is_empty() {
            return;
        }
        let fill = Color::rgb(200, 200, 200);
        let frame = Color::rgb(120, 120, 120);
        self.fill_rect(rect, fill);
        let one = 1.0;
        self.fill_rect(Rect::new(rect.x, rect.y, rect.width, one), frame);
        self.fill_rect(
            Rect::new(rect.x, rect.y + rect.height - one, rect.width, one),
            frame,
        );
        self.fill_rect(Rect::new(rect.x, rect.y, one, rect.height), frame);
        self.fill_rect(
            Rect::new(rect.x + rect.width - one, rect.y, one, rect.height),
            frame,
        );
    }

    /// Executes a paint display list in order.
    pub fn execute(&mut self, commands: &[PaintCommand]) {
        for command in commands {
            match command {
                PaintCommand::FillRect { rect, color } => self.fill_rect(*rect, *color),
                PaintCommand::FillText {
                    x,
                    baseline,
                    text,
                    color,
                    font_size,
                    bold,
                } => self.draw_text(*x, *baseline, text, *color, *font_size, *bold),
                PaintCommand::ImagePlaceholder { rect } => self.draw_image_placeholder(*rect),
            }
        }
    }

    /// Executes only the commands whose bounds intersect `clip` and confines
    /// every pixel write to that rectangle.
    ///
    /// This is the raster side of damage-based incremental painting: skipped
    /// commands cannot touch `clip`, and partially overlapping commands are
    /// clipped instead of being blended twice into undamaged pixels.
    pub fn execute_clipped(&mut self, commands: &[PaintCommand], clip: Rect) {
        let previous = self.clip;
        self.set_clip(Some(clip));
        for command in commands {
            if let Some(bounds) = command_bounds(command) {
                if bounds.intersect(clip).is_none() {
                    continue;
                }
            }
            match command {
                PaintCommand::FillRect { rect, color } => self.fill_rect(*rect, *color),
                PaintCommand::FillText {
                    x,
                    baseline,
                    text,
                    color,
                    font_size,
                    bold,
                } => self.draw_text(*x, *baseline, text, *color, *font_size, *bold),
                PaintCommand::ImagePlaceholder { rect } => self.draw_image_placeholder(*rect),
            }
        }
        self.clip = previous;
    }

    /// Stable FNV-1a 32-bit checksum over the raw pixel buffer.
    pub fn checksum(&self) -> u32 {
        let mut hash: u32 = 0x811c_9dc5;
        for byte in &self.pixels {
            hash ^= *byte as u32;
            hash = hash.wrapping_mul(0x0100_0193);
        }
        hash
    }

    /// Encodes the canvas as a binary PPM (P6) image.
    pub fn to_ppm(&self) -> Vec<u8> {
        let mut output = Vec::with_capacity(self.pixels.len() + 32);
        output.extend_from_slice(format!("P6\n{} {}\n255\n", self.width, self.height).as_bytes());
        output.extend_from_slice(&self.pixels);
        output
    }
}

/// Renders a display list into a fresh canvas.
pub fn render(commands: &[PaintCommand], width: u32, height: u32) -> Canvas {
    let mut canvas = Canvas::new(width, height);
    canvas.execute(commands);
    canvas
}

/// Conservative device-space bounds of a paint command.
fn command_bounds(command: &PaintCommand) -> Option<Rect> {
    match command {
        PaintCommand::FillRect { rect, .. } | PaintCommand::ImagePlaceholder { rect } => {
            Some(*rect)
        }
        PaintCommand::FillText {
            x,
            baseline,
            text,
            font_size,
            ..
        } => {
            // Glyph metrics are not available here, so bound the run
            // generously: a wide advance per character plus full ascent and
            // descent. Overestimating only costs extra rasterisation.
            let width = (text.chars().count() as f32 + 1.0) * font_size.max(1.0);
            let ascent = font_size.max(1.0) * 1.5;
            let descent = font_size.max(1.0) * 0.5;
            Some(Rect::new(*x, *baseline - ascent, width, ascent + descent))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vhe_layout::Rect;

    #[test]
    fn new_canvas_is_white() {
        let canvas = Canvas::new(4, 3);
        assert_eq!(canvas.width(), 4);
        assert_eq!(canvas.height(), 3);
        assert_eq!(canvas.pixel(0, 0), Some([255, 255, 255]));
        assert_eq!(canvas.pixel(3, 2), Some([255, 255, 255]));
        assert_eq!(canvas.pixel(4, 0), None);
    }

    #[test]
    fn clipped_execution_does_not_touch_pixels_outside_the_clip() {
        let mut canvas = Canvas::new(10, 10);
        let clip = Rect::new(0.0, 0.0, 5.0, 10.0);
        canvas.execute_clipped(
            &[PaintCommand::FillRect {
                rect: Rect::new(0.0, 0.0, 10.0, 10.0),
                color: Color::rgb(255, 0, 0),
            }],
            clip,
        );
        let pixel = |canvas: &Canvas, x: usize, y: usize| {
            let offset = (y * 10 + x) * 3;
            (
                canvas.pixels()[offset],
                canvas.pixels()[offset + 1],
                canvas.pixels()[offset + 2],
            )
        };
        assert_eq!(pixel(&canvas, 2, 2), (255, 0, 0));
        assert_eq!(pixel(&canvas, 7, 2), (255, 255, 255));
    }

    #[test]
    fn fill_rect_clips_and_blends() {
        let mut canvas = Canvas::new(4, 4);
        canvas.fill_rect(Rect::new(1.0, 1.0, 10.0, 10.0), Color::rgb(10, 20, 30));
        assert_eq!(canvas.pixel(1, 1), Some([10, 20, 30]));
        assert_eq!(canvas.pixel(3, 3), Some([10, 20, 30]));
        assert_eq!(canvas.pixel(0, 0), Some([255, 255, 255]));

        let mut canvas = Canvas::new(2, 2);
        canvas.fill_rect(
            Rect::new(0.0, 0.0, 2.0, 2.0),
            Color {
                r: 0,
                g: 0,
                b: 0,
                a: 128,
            },
        );
        let pixel = canvas.pixel(0, 0).unwrap();
        assert!(pixel[0] < 200 && pixel[0] > 100, "pixel was {:?}", pixel);
    }

    #[test]
    fn draws_text_and_image_placeholder() {
        let mut canvas = Canvas::new(32, 16);
        canvas.draw_text(0.0, 8.0, "A", Color::rgb(0, 0, 0), 8.0, false);
        assert_ne!(canvas.pixel(1, 1), Some([255, 255, 255]));

        canvas.draw_image_placeholder(Rect::new(16.0, 0.0, 8.0, 8.0));
        assert_eq!(canvas.pixel(20, 4), Some([200, 200, 200]));
        assert_eq!(canvas.pixel(16, 0), Some([120, 120, 120]));
    }

    #[test]
    fn checksum_is_stable_and_ppm_header_is_correct() {
        let canvas = Canvas::new(2, 2);
        let first = canvas.checksum();
        let second = Canvas::new(2, 2).checksum();
        assert_eq!(first, second);

        let ppm = canvas.to_ppm();
        assert!(ppm.starts_with(b"P6\n2 2\n255\n"));
        assert_eq!(ppm.len(), 11 + 2 * 2 * 3);
    }
}
