//! Damage-tracking RGB surface shared by every presentation backend.

use vhe_paint::Canvas;

/// A rectangle of pixels that changed during the last present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Damage {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Damage {
    pub fn area(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    /// Clips this rectangle to `width` x `height`; `None` when empty.
    pub fn clamp_to(&self, width: u32, height: u32) -> Option<Damage> {
        let x0 = self.x.min(width);
        let y0 = self.y.min(height);
        let x1 = self.x.saturating_add(self.width).min(width);
        let y1 = self.y.saturating_add(self.height).min(height);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some(Damage {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        })
    }
}

/// A top-left-origin RGB888 surface that mirrors the last rendered canvas.
///
/// Keeping the previous frame lets [`Surface::present`] report the bounding box
/// of changed pixels so a native backend can repaint only that region.
pub struct Surface {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Surface {
    pub fn new(width: u32, height: u32) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        Self {
            width,
            height,
            pixels: vec![255u8; Self::byte_len(width, height)],
        }
    }

    fn byte_len(width: u32, height: u32) -> usize {
        (width as usize) * (height as usize) * 3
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

    /// Resizes the surface, clearing it to opaque white. Returns whether the
    /// dimensions actually changed.
    pub fn resize(&mut self, width: u32, height: u32) -> bool {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.width && height == self.height {
            return false;
        }
        self.width = width;
        self.height = height;
        self.pixels = vec![255u8; Self::byte_len(width, height)];
        true
    }

    /// Copies `canvas` into the surface and returns the changed region.
    ///
    /// A size change reports the whole surface; an identical frame reports
    /// `None`.
    pub fn present(&mut self, canvas: &Canvas) -> Option<Damage> {
        let width = canvas.width().max(1);
        let height = canvas.height().max(1);
        let source = canvas.pixels();
        if width != self.width || height != self.height {
            self.width = width;
            self.height = height;
            self.pixels = source.to_vec();
            return Some(Damage {
                x: 0,
                y: 0,
                width,
                height,
            });
        }
        let mut min_x = u32::MAX;
        let mut min_y = u32::MAX;
        let mut max_x = 0u32;
        let mut max_y = 0u32;
        let mut changed = false;
        for y in 0..height {
            let row = (y as usize) * (width as usize) * 3;
            for x in 0..width {
                let offset = row + (x as usize) * 3;
                if self.pixels[offset..offset + 3] != source[offset..offset + 3] {
                    changed = true;
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }
        if !changed {
            return None;
        }
        self.pixels.copy_from_slice(source);
        Some(Damage {
            x: min_x,
            y: min_y,
            width: max_x - min_x + 1,
            height: max_y - min_y + 1,
        })
    }

    /// Copies only `damage` from `canvas` into the surface.
    ///
    /// Returns the clipped region that was copied, or `None` when the region is
    /// empty. Size changes fall back to a full [`Surface::present`].
    pub fn present_region(&mut self, canvas: &Canvas, damage: Damage) -> Option<Damage> {
        if canvas.width() != self.width || canvas.height() != self.height {
            return self.present(canvas);
        }
        let region = damage.clamp_to(self.width, self.height)?;
        let source = canvas.pixels();
        let row_bytes = (self.width as usize) * 3;
        for y in region.y..(region.y + region.height) {
            let row = (y as usize) * row_bytes;
            let start = row + (region.x as usize) * 3;
            let end = start + (region.width as usize) * 3;
            self.pixels[start..end].copy_from_slice(&source[start..end]);
        }
        Some(region)
    }

    /// Converts only `damage` to a tightly packed BGRA buffer.
    pub fn to_bgra_region(&self, damage: Damage) -> Vec<u8> {
        let width = damage.width as usize;
        let height = damage.height as usize;
        let mut out = vec![0u8; width * height * 4];
        if width == 0 || height == 0 {
            return out;
        }
        let stride = (self.width as usize) * 3;
        for row in 0..height {
            let source_row = (damage.y as usize + row) * stride + (damage.x as usize) * 3;
            let target_row = row * width * 4;
            for column in 0..width {
                let source = source_row + column * 3;
                let target = target_row + column * 4;
                out[target] = self.pixels[source + 2];
                out[target + 1] = self.pixels[source + 1];
                out[target + 2] = self.pixels[source];
                out[target + 3] = 255;
            }
        }
        out
    }

    /// Converts the whole surface to the 32-bit BGRA layout used by Win32 DIBs.
    pub fn to_bgra(&self) -> Vec<u8> {
        let mut out = vec![0u8; (self.width as usize) * (self.height as usize) * 4];
        self.blit_bgra(&mut out)
            .expect("buffer sized by to_bgra is always large enough");
        out
    }

    /// Writes the surface into `out` as BGRA. Returns the required length when
    /// the buffer is too small.
    pub fn blit_bgra(&self, out: &mut [u8]) -> Result<(), usize> {
        let needed = (self.width as usize) * (self.height as usize) * 4;
        if out.len() < needed {
            return Err(needed);
        }
        for index in 0..(self.width as usize) * (self.height as usize) {
            let source = index * 3;
            let target = index * 4;
            out[target] = self.pixels[source + 2];
            out[target + 1] = self.pixels[source + 1];
            out[target + 2] = self.pixels[source];
            out[target + 3] = 255;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vhe_layout::Rect;
    use vhe_style::Color;

    #[test]
    fn surface_starts_white_and_reports_no_change_for_identical_frames() {
        let mut surface = Surface::new(4, 3);
        assert_eq!(surface.pixels().len(), 4 * 3 * 3);
        assert!(surface.pixels().iter().all(|byte| *byte == 255));
        let canvas = Canvas::new(4, 3);
        assert_eq!(surface.present(&canvas), None);
    }

    #[test]
    fn present_reports_the_bounding_box_of_changed_pixels() {
        let mut surface = Surface::new(8, 6);
        let mut canvas = Canvas::new(8, 6);
        canvas.fill_rect(Rect::new(2.0, 1.0, 3.0, 2.0), Color::rgb(10, 20, 30));
        let damage = surface
            .present(&canvas)
            .expect("first present changes pixels");
        assert_eq!(
            damage,
            Damage {
                x: 2,
                y: 1,
                width: 3,
                height: 2
            }
        );
        assert_eq!(surface.pixels()[(8 + 2) * 3], 10);
        assert_eq!(surface.present(&canvas), None);
    }

    #[test]
    fn present_resizes_and_reports_the_whole_surface() {
        let mut surface = Surface::new(2, 2);
        let canvas = Canvas::new(5, 4);
        let damage = surface.present(&canvas).expect("size change is a change");
        assert_eq!(
            damage,
            Damage {
                x: 0,
                y: 0,
                width: 5,
                height: 4
            }
        );
        assert_eq!(surface.width(), 5);
        assert_eq!(surface.height(), 4);
    }

    #[test]
    fn bgra_conversion_reorders_channels_and_sets_opaque_alpha() {
        let mut surface = Surface::new(1, 1);
        let mut canvas = Canvas::new(1, 1);
        canvas.fill_rect(Rect::new(0.0, 0.0, 1.0, 1.0), Color::rgb(1, 2, 3));
        surface.present(&canvas);
        assert_eq!(surface.to_bgra(), vec![3, 2, 1, 255]);
        let mut small = [0u8; 2];
        assert_eq!(surface.blit_bgra(&mut small), Err(4));
    }

    #[test]
    fn present_region_copies_only_the_damaged_rectangle() {
        let mut surface = Surface::new(4, 2);
        let mut canvas = Canvas::new(4, 2);
        canvas.fill_rect(Rect::new(2.0, 0.0, 2.0, 1.0), Color::rgb(9, 8, 7));
        let region = Damage {
            x: 2,
            y: 0,
            width: 2,
            height: 1,
        };
        assert_eq!(surface.present_region(&canvas, region), Some(region));
        assert_eq!(surface.pixels()[(2) * 3], 9);
        // Pixels outside the damage rect keep the previous white frame.
        assert_eq!(surface.pixels()[3], 255);
        assert_eq!(surface.pixels()[4], 255);
    }

    #[test]
    fn damage_clamping_and_region_conversion_are_tight() {
        let mut surface = Surface::new(3, 2);
        let mut canvas = Canvas::new(3, 2);
        canvas.fill_rect(Rect::new(1.0, 1.0, 2.0, 1.0), Color::rgb(4, 5, 6));
        surface.present(&canvas);
        let region = Damage {
            x: 1,
            y: 1,
            width: 5,
            height: 5,
        };
        let clamped = region.clamp_to(3, 2).unwrap();
        assert_eq!(
            clamped,
            Damage {
                x: 1,
                y: 1,
                width: 2,
                height: 1
            }
        );
        assert_eq!(
            surface.to_bgra_region(clamped),
            vec![6, 5, 4, 255, 6, 5, 4, 255]
        );
        assert_eq!(
            Damage {
                x: 10,
                y: 10,
                width: 1,
                height: 1
            }
            .clamp_to(3, 2),
            None
        );
    }
}
