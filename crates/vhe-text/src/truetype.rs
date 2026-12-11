//! Minimal TrueType/OpenType (glyf outlines) loader and scanline rasteriser.
//!
//! Supported: sfnt version 1.0 / `true`, `head`, `maxp`, `hhea`, `hmtx`,
//! `loca`, `glyf` and `cmap` subtables in format 4 and 12. Composite glyphs,
//! CFF (`OTTO`) outlines, hinting and vertical metrics are not implemented.
//! Coverage is produced by 4x4 supersampled nonzero-winding scan conversion.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Loader/rasteriser error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FontError {
    Truncated,
    BadFormat,
    MissingTable(&'static str),
    Unsupported(&'static str),
}

type Result<T> = std::result::Result<T, FontError>;

struct Reader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn u8(&mut self) -> Result<u8> {
        let value = *self.data.get(self.position).ok_or(FontError::Truncated)?;
        self.position += 1;
        Ok(value)
    }

    fn u16(&mut self) -> Result<u16> {
        let bytes = self
            .data
            .get(self.position..self.position + 2)
            .ok_or(FontError::Truncated)?;
        self.position += 2;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn i16(&mut self) -> Result<i16> {
        Ok(self.u16()? as i16)
    }

    fn skip(&mut self, count: usize) -> Result<()> {
        if self.position + count > self.data.len() {
            return Err(FontError::Truncated);
        }
        self.position += count;
        Ok(())
    }
}

fn read_u16(data: &[u8], offset: usize) -> Result<u16> {
    let bytes = data.get(offset..offset + 2).ok_or(FontError::Truncated)?;
    Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn read_i16(data: &[u8], offset: usize) -> Result<i16> {
    Ok(read_u16(data, offset)? as i16)
}

fn read_u32(data: &[u8], offset: usize) -> Result<u32> {
    let bytes = data.get(offset..offset + 4).ok_or(FontError::Truncated)?;
    Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// A single on/off-curve point of a TrueType contour, in font units (y up).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphPoint {
    pub x: f32,
    pub y: f32,
    pub on_curve: bool,
}

/// Rasterised glyph coverage bitmap positioned relative to the pen origin.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphBitmap {
    pub width: u32,
    pub height: u32,
    /// Horizontal offset from the pen position to the left edge, in pixels.
    pub left: i32,
    /// Vertical distance from the baseline up to the top edge, in pixels.
    pub top: i32,
    /// Row-major alpha coverage, 0 = transparent, 255 = opaque.
    pub coverage: Vec<u8>,
}

/// Shared cache of rasterised glyphs keyed by `(codepoint, font_size bits)`.
type GlyphCache = Arc<Mutex<HashMap<(u32, u32), Option<GlyphBitmap>>>>;

/// Parsed font face backed by the original file bytes.
#[derive(Clone, Debug)]
pub struct Font {
    data: Vec<u8>,
    tables: HashMap<[u8; 4], (usize, usize)>,
    units_per_em: u16,
    index_to_loc_format: i16,
    num_glyphs: u16,
    ascent: i16,
    descent: i16,
    line_gap: i16,
    number_of_h_metrics: u16,
    cmap: HashMap<u32, u16>,
    /// Rasterised glyphs keyed by `(codepoint, font_size bits)`. The cache is
    /// shared between clones so repeated renders reuse glyph coverage.
    glyph_cache: GlyphCache,
}

impl Font {
    /// Parses an sfnt font. CFF-flavoured OpenType (`OTTO`) is rejected.
    pub fn parse(data: Vec<u8>) -> Result<Font> {
        if data.len() < 12 {
            return Err(FontError::Truncated);
        }
        let version = read_u32(&data, 0)?;
        match version {
            0x0001_0000 | 0x7472_7565 => {}
            0x4F54_544F => return Err(FontError::Unsupported("CFF outlines (OTTO)")),
            _ => return Err(FontError::BadFormat),
        }
        let table_count = read_u16(&data, 4)? as usize;
        let mut tables = HashMap::new();
        for index in 0..table_count {
            let record = 12 + index * 16;
            let tag = data.get(record..record + 4).ok_or(FontError::Truncated)?;
            let tag: [u8; 4] = [tag[0], tag[1], tag[2], tag[3]];
            let offset = read_u32(&data, record + 8)? as usize;
            let length = read_u32(&data, record + 12)? as usize;
            if offset
                .checked_add(length)
                .map(|end| end > data.len())
                .unwrap_or(true)
            {
                return Err(FontError::Truncated);
            }
            tables.insert(tag, (offset, length));
        }

        let head = *tables.get(b"head").ok_or(FontError::MissingTable("head"))?;
        let maxp = *tables.get(b"maxp").ok_or(FontError::MissingTable("maxp"))?;
        let hhea = *tables.get(b"hhea").ok_or(FontError::MissingTable("hhea"))?;
        let hmtx = *tables.get(b"hmtx").ok_or(FontError::MissingTable("hmtx"))?;
        let loca = *tables.get(b"loca").ok_or(FontError::MissingTable("loca"))?;
        let glyf = *tables.get(b"glyf").ok_or(FontError::MissingTable("glyf"))?;
        let cmap_table = *tables.get(b"cmap").ok_or(FontError::MissingTable("cmap"))?;

        let units_per_em = read_u16(&data, head.0 + 18)?;
        if units_per_em == 0 {
            return Err(FontError::BadFormat);
        }
        let index_to_loc_format = read_i16(&data, head.0 + 50)?;
        let num_glyphs = read_u16(&data, maxp.0 + 4)?;
        let ascent = read_i16(&data, hhea.0 + 4)?;
        let descent = read_i16(&data, hhea.0 + 6)?;
        let line_gap = read_i16(&data, hhea.0 + 8)?;
        let number_of_h_metrics = read_u16(&data, hhea.0 + 34)?;

        let _ = (hmtx, loca, glyf);
        let cmap = parse_cmap(&data, cmap_table.0)?;

        Ok(Font {
            data,
            tables,
            units_per_em,
            index_to_loc_format,
            num_glyphs,
            ascent,
            descent,
            line_gap,
            number_of_h_metrics,
            cmap,
            glyph_cache: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    pub fn units_per_em(&self) -> u16 {
        self.units_per_em
    }

    pub fn ascent(&self) -> i16 {
        self.ascent
    }

    pub fn descent(&self) -> i16 {
        self.descent
    }

    pub fn line_gap(&self) -> i16 {
        self.line_gap
    }

    pub fn glyph_index(&self, character: char) -> Option<u16> {
        self.cmap.get(&(character as u32)).copied()
    }

    /// Advance width in pixels for `character` at `font_size` pixels.
    pub fn advance(&self, character: char, font_size: f32) -> f32 {
        let glyph = self.glyph_index(character).unwrap_or(0);
        let units = self.advance_units(glyph);
        units as f32 * font_size / self.units_per_em as f32
    }

    fn advance_units(&self, glyph: u16) -> u16 {
        let Some((offset, _)) = self.tables.get(b"hmtx") else {
            return 0;
        };
        let metrics = self.number_of_h_metrics.max(1) as usize;
        let index = (glyph as usize).min(metrics - 1);
        read_u16(&self.data, offset + index * 4).unwrap_or(0)
    }

    /// Decodes a glyph into contours of on/off-curve points in font units.
    pub fn glyph_contours(&self, glyph: u16) -> Vec<Vec<GlyphPoint>> {
        let Some(&(loca_offset, loca_length)) = self.tables.get(b"loca") else {
            return Vec::new();
        };
        let Some(&(glyf_offset, glyf_length)) = self.tables.get(b"glyf") else {
            return Vec::new();
        };
        if glyph >= self.num_glyphs {
            return Vec::new();
        }
        let entry = glyph as usize;
        let (start, end) = if self.index_to_loc_format == 0 {
            let offset = loca_offset + entry * 2;
            if offset + 4 > loca_offset + loca_length {
                return Vec::new();
            }
            let start = read_u16(&self.data, offset).unwrap_or(0) as usize * 2;
            let end = read_u16(&self.data, offset + 2).unwrap_or(0) as usize * 2;
            (start, end)
        } else {
            let offset = loca_offset + entry * 4;
            if offset + 8 > loca_offset + loca_length {
                return Vec::new();
            }
            let start = read_u32(&self.data, offset).unwrap_or(0) as usize;
            let end = read_u32(&self.data, offset + 4).unwrap_or(0) as usize;
            (start, end)
        };
        if end <= start || end > glyf_length {
            return Vec::new();
        }
        let glyph_data = &self.data[glyf_offset + start..glyf_offset + end];
        parse_simple_glyph(glyph_data)
    }

    /// Converts the glyph outline to a coverage bitmap at `font_size` pixels.
    ///
    /// Results are cached per `(codepoint, font_size)` because outline scan
    /// conversion is comparatively expensive during page rasterisation.
    pub fn rasterize(&self, character: char, font_size: f32) -> Option<GlyphBitmap> {
        if font_size <= 0.0 {
            return None;
        }
        let key = (character as u32, font_size.to_bits());
        if let Some(cached) = self
            .glyph_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&key)
        {
            return cached.clone();
        }
        let glyph = self.glyph_index(character);
        let result = glyph.and_then(|glyph| {
            let contours = self.glyph_contours(glyph);
            if contours.is_empty() {
                return None;
            }
            let scale = font_size / self.units_per_em as f32;
            rasterize_contours(&contours, scale)
        });
        self.glyph_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key, result.clone());
        result
    }
}

/// Decodes a simple `glyf` entry. Composite glyphs yield an empty outline.
fn parse_simple_glyph(data: &[u8]) -> Vec<Vec<GlyphPoint>> {
    let mut reader = Reader::new(data);
    let Ok(contour_count) = reader.i16() else {
        return Vec::new();
    };
    if contour_count <= 0 {
        // Empty glyph or composite glyph (unsupported).
        return Vec::new();
    }
    let contour_count = contour_count as usize;
    // Skip the glyph bounding box (xMin, yMin, xMax, yMax).
    if reader.skip(8).is_err() {
        return Vec::new();
    }
    let mut end_points = Vec::with_capacity(contour_count);
    for _ in 0..contour_count {
        match reader.u16() {
            Ok(value) => end_points.push(value as usize),
            Err(_) => return Vec::new(),
        }
    }
    let point_count = end_points.last().map(|end| end + 1).unwrap_or(0);
    let Ok(instruction_length) = reader.u16() else {
        return Vec::new();
    };
    if reader.skip(instruction_length as usize).is_err() {
        return Vec::new();
    }
    let mut flags = Vec::with_capacity(point_count);
    while flags.len() < point_count {
        let Ok(flag) = reader.u8() else {
            return Vec::new();
        };
        flags.push(flag);
        if flag & 0x08 != 0 {
            let Ok(repeat) = reader.u8() else {
                return Vec::new();
            };
            for _ in 0..repeat {
                flags.push(flag);
                if flags.len() >= point_count {
                    break;
                }
            }
        }
    }
    let mut xs = Vec::with_capacity(point_count);
    let mut value: i32 = 0;
    for flag in &flags {
        let delta = decode_coordinate(&mut reader, *flag, 0x02, 0x10);
        let Some(delta) = delta else {
            return Vec::new();
        };
        value += delta;
        xs.push(value as f32);
    }
    let mut ys = Vec::with_capacity(point_count);
    let mut value: i32 = 0;
    for flag in &flags {
        let delta = decode_coordinate(&mut reader, *flag, 0x04, 0x20);
        let Some(delta) = delta else {
            return Vec::new();
        };
        value += delta;
        ys.push(value as f32);
    }
    let mut contours = Vec::with_capacity(contour_count);
    let mut start = 0usize;
    for end in end_points {
        if end < start || end >= point_count {
            return Vec::new();
        }
        let mut contour = Vec::with_capacity(end - start + 1);
        for index in start..=end {
            contour.push(GlyphPoint {
                x: xs[index],
                y: ys[index],
                on_curve: flags[index] & 0x01 != 0,
            });
        }
        contours.push(contour);
        start = end + 1;
    }
    contours
}

fn decode_coordinate(reader: &mut Reader, flag: u8, short: u8, same: u8) -> Option<i32> {
    if flag & short != 0 {
        let value = reader.u8().ok()? as i32;
        Some(if flag & same != 0 { value } else { -value })
    } else if flag & same != 0 {
        Some(0)
    } else {
        Some(reader.i16().ok()? as i32)
    }
}

fn parse_cmap(data: &[u8], offset: usize) -> Result<HashMap<u32, u16>> {
    let subtable_count = read_u16(data, offset + 2)? as usize;
    let mut best: Option<(usize, u16)> = None;
    for index in 0..subtable_count {
        let record = offset + 4 + index * 8;
        let platform = read_u16(data, record)?;
        let encoding = read_u16(data, record + 2)?;
        let subtable = read_u32(data, record + 4)? as usize;
        let format = read_u16(data, offset + subtable)?;
        let priority = match (platform, encoding, format) {
            (3, 10, 12) | (0, 4, 12) => 3,
            (3, 1, 4) | (0, 3, 4) => 2,
            (0, 0, 4) | (3, 0, 4) => 1,
            _ => 0,
        };
        if priority > 0 {
            let position = offset + subtable;
            if best.map(|(_, current)| priority > current).unwrap_or(true) {
                best = Some((position, priority));
            }
        }
    }
    let (position, _) = best.ok_or(FontError::Unsupported("cmap subtable"))?;
    let format = read_u16(data, position)?;
    match format {
        4 => parse_cmap_format4(data, position),
        12 => parse_cmap_format12(data, position),
        _ => Err(FontError::Unsupported("cmap format")),
    }
}

fn parse_cmap_format4(data: &[u8], offset: usize) -> Result<HashMap<u32, u16>> {
    let seg_count = read_u16(data, offset + 6)? as usize / 2;
    let end_codes = offset + 14;
    let start_codes = end_codes + seg_count * 2 + 2;
    let id_deltas = start_codes + seg_count * 2;
    let id_range_offsets = id_deltas + seg_count * 2;
    let mut map = HashMap::new();
    for segment in 0..seg_count {
        let end = read_u16(data, end_codes + segment * 2)?;
        let start = read_u16(data, start_codes + segment * 2)?;
        let delta = read_i16(data, id_deltas + segment * 2)?;
        let range_offset = read_u16(data, id_range_offsets + segment * 2)?;
        if start > end {
            continue;
        }
        for code in start..=end {
            let glyph = if range_offset == 0 {
                (code as i32 + delta as i32) as u16
            } else {
                let glyph_offset = id_range_offsets
                    + segment * 2
                    + range_offset as usize
                    + (code - start) as usize * 2;
                match read_u16(data, glyph_offset) {
                    Ok(0) => continue,
                    Ok(value) => {
                        if delta == 0 {
                            value
                        } else {
                            (value as i32 + delta as i32) as u16
                        }
                    }
                    Err(_) => continue,
                }
            };
            if glyph != 0 {
                map.insert(code as u32, glyph);
            }
        }
    }
    Ok(map)
}

fn parse_cmap_format12(data: &[u8], offset: usize) -> Result<HashMap<u32, u16>> {
    let group_count = read_u32(data, offset + 12)? as usize;
    let mut map = HashMap::new();
    for group in 0..group_count {
        let record = offset + 16 + group * 12;
        let start = read_u32(data, record)?;
        let end = read_u32(data, record + 4)?;
        let start_glyph = read_u32(data, record + 8)?;
        if start > end {
            continue;
        }
        // Guard against absurd ranges in malformed fonts.
        if end - start > 0x1_0000 {
            continue;
        }
        for code in start..=end {
            let glyph = start_glyph + (code - start);
            if glyph != 0 && glyph <= u16::MAX as u32 {
                map.insert(code, glyph as u16);
            }
        }
    }
    Ok(map)
}

fn midpoint(a: GlyphPoint, b: GlyphPoint) -> GlyphPoint {
    GlyphPoint {
        x: (a.x + b.x) / 2.0,
        y: (a.y + b.y) / 2.0,
        on_curve: true,
    }
}

/// Flattens one contour into a closed polygon, sampling quadratic Béziers.
fn flatten_contour(points: &[GlyphPoint]) -> Vec<(f32, f32)> {
    if points.is_empty() {
        return Vec::new();
    }
    // Ensure there is at least one on-curve anchor; synthesize implied anchors
    // when every point is off-curve.
    let mut working: Vec<GlyphPoint> = points.to_vec();
    if !working.iter().any(|point| point.on_curve) {
        let mut expanded = Vec::with_capacity(working.len() * 2);
        for index in 0..working.len() {
            let current = working[index];
            let next = working[(index + 1) % working.len()];
            expanded.push(current);
            expanded.push(midpoint(current, next));
        }
        working = expanded;
    }
    let start = working.iter().position(|point| point.on_curve).unwrap_or(0);
    let start_point = working[start];
    let mut polygon = vec![(start_point.x, start_point.y)];
    let mut current = (start_point.x, start_point.y);
    let mut control: Option<GlyphPoint> = None;
    let count = working.len();
    for step in 1..=count {
        let point = working[(start + step) % count];
        if point.on_curve {
            if let Some(control) = control.take() {
                flatten_quadratic(current, control, point, &mut polygon);
            } else {
                polygon.push((point.x, point.y));
            }
            current = (point.x, point.y);
        } else if let Some(previous) = control.take() {
            let implied = midpoint(previous, point);
            flatten_quadratic(current, previous, implied, &mut polygon);
            current = (implied.x, implied.y);
            control = Some(point);
        } else {
            control = Some(point);
        }
    }
    if let Some(control) = control {
        flatten_quadratic(current, control, start_point, &mut polygon);
    }
    polygon
}

fn flatten_quadratic(
    start: (f32, f32),
    control: GlyphPoint,
    end: GlyphPoint,
    out: &mut Vec<(f32, f32)>,
) {
    const STEPS: usize = 8;
    for step in 1..=STEPS {
        let t = step as f32 / STEPS as f32;
        let inv = 1.0 - t;
        let x = inv * inv * start.0 + 2.0 * inv * t * control.x + t * t * end.x;
        let y = inv * inv * start.1 + 2.0 * inv * t * control.y + t * t * end.y;
        out.push((x, y));
    }
}

fn rasterize_contours(contours: &[Vec<GlyphPoint>], scale: f32) -> Option<GlyphBitmap> {
    let mut polygons: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for contour in contours {
        let polygon = flatten_contour(contour);
        if polygon.len() < 3 {
            continue;
        }
        let scaled: Vec<(f32, f32)> = polygon
            .iter()
            .map(|(x, y)| (x * scale, y * scale))
            .collect();
        for (x, y) in &scaled {
            min_x = min_x.min(*x);
            min_y = min_y.min(*y);
            max_x = max_x.max(*x);
            max_y = max_y.max(*y);
        }
        polygons.push(scaled);
    }
    if polygons.is_empty() || !min_x.is_finite() {
        return None;
    }
    let left = min_x.floor();
    let top = max_y.ceil();
    let right = max_x.ceil();
    let bottom = min_y.floor();
    let width = ((right - left).round() as i64).max(1) as u32;
    let height = ((top - bottom).round() as i64).max(1) as u32;
    if width > 4096 || height > 4096 {
        return None;
    }

    const SUBSAMPLES: u32 = 4;
    let samples = SUBSAMPLES * SUBSAMPLES;
    let mut coverage = vec![0u8; (width as usize) * (height as usize)];
    for py in 0..height {
        for px in 0..width {
            let mut inside = 0u32;
            for sy in 0..SUBSAMPLES {
                for sx in 0..SUBSAMPLES {
                    let fx = left + px as f32 + (sx as f32 + 0.5) / SUBSAMPLES as f32;
                    let fy = top - py as f32 - (sy as f32 + 0.5) / SUBSAMPLES as f32;
                    if winding_inside(&polygons, fx, fy) {
                        inside += 1;
                    }
                }
            }
            if inside > 0 {
                coverage[(py as usize) * (width as usize) + px as usize] =
                    ((inside * 255) / samples) as u8;
            }
        }
    }
    Some(GlyphBitmap {
        width,
        height,
        left: left as i32,
        top: top as i32,
        coverage,
    })
}

fn winding_inside(polygons: &[Vec<(f32, f32)>], px: f32, py: f32) -> bool {
    let mut winding = 0i32;
    for polygon in polygons {
        let count = polygon.len();
        for index in 0..count {
            let (x1, y1) = polygon[index];
            let (x2, y2) = polygon[(index + 1) % count];
            if (y1 <= py && y2 > py) || (y2 <= py && y1 > py) {
                let t = (py - y1) / (y2 - y1);
                let intersection = x1 + t * (x2 - x1);
                if intersection > px {
                    winding += if y2 > y1 { 1 } else { -1 };
                }
            }
        }
    }
    winding != 0
}

/// Loads a font from `VANTHEOR_FONT` or a small set of common system paths.
/// Returns `None` when no usable font is available.
pub fn system_font() -> Option<Font> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(path) = std::env::var("VANTHEOR_FONT") {
        if !path.is_empty() {
            candidates.push(PathBuf::from(path));
        }
    }
    candidates.extend(
        [
            "C:/Windows/Fonts/segoeui.ttf",
            "C:/Windows/Fonts/arial.ttf",
            "C:/Windows/Fonts/tahoma.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            "/System/Library/Fonts/Helvetica.ttc",
        ]
        .iter()
        .map(PathBuf::from),
    );
    for path in candidates {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if let Ok(font) = Font::parse(bytes) {
            return Some(font);
        }
    }
    None
}

/// Cached system font used by the default render pipeline.
pub fn default_font() -> Option<Font> {
    use std::sync::OnceLock;
    static FONT: OnceLock<Option<Font>> = OnceLock::new();
    FONT.get_or_init(system_font).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_truncated_and_cff_data() {
        assert_eq!(Font::parse(vec![0, 1]).err(), Some(FontError::Truncated));
        let mut otto = vec![0u8; 12];
        otto[..4].copy_from_slice(&0x4F54_544Fu32.to_be_bytes());
        assert_eq!(
            Font::parse(otto).err(),
            Some(FontError::Unsupported("CFF outlines (OTTO)"))
        );
        let mut unknown = vec![0u8; 12];
        unknown[..4].copy_from_slice(&0xDEAD_BEEFu32.to_be_bytes());
        assert_eq!(Font::parse(unknown).err(), Some(FontError::BadFormat));
    }

    #[test]
    fn rasterises_a_square_contour() {
        // A 100x100 square in font units at 1:1 scale covers 100x100 px.
        let square = vec![
            GlyphPoint {
                x: 0.0,
                y: 0.0,
                on_curve: true,
            },
            GlyphPoint {
                x: 100.0,
                y: 0.0,
                on_curve: true,
            },
            GlyphPoint {
                x: 100.0,
                y: 100.0,
                on_curve: true,
            },
            GlyphPoint {
                x: 0.0,
                y: 100.0,
                on_curve: true,
            },
        ];
        let bitmap = rasterize_contours(&[square], 1.0).expect("bitmap");
        assert_eq!(bitmap.width, 100);
        assert_eq!(bitmap.height, 100);
        assert_eq!(bitmap.top, 100);
        assert_eq!(bitmap.left, 0);
        assert_eq!(bitmap.coverage[0], 255);
        assert_eq!(bitmap.coverage[50 * 100 + 50], 255);
    }

    #[test]
    fn quadratic_curve_is_flattened_and_filled() {
        // A closed shape with one off-curve control point.
        let contour = vec![
            GlyphPoint {
                x: 0.0,
                y: 0.0,
                on_curve: true,
            },
            GlyphPoint {
                x: 50.0,
                y: 100.0,
                on_curve: false,
            },
            GlyphPoint {
                x: 100.0,
                y: 0.0,
                on_curve: true,
            },
        ];
        let polygon = flatten_contour(&contour);
        assert!(polygon.len() > 4);
        let bitmap = rasterize_contours(&[contour], 1.0).expect("bitmap");
        assert!(bitmap.width > 90);
        // The interior of the arch should be filled.
        assert!(bitmap.coverage.iter().any(|value| *value > 0));
    }

    #[test]
    fn system_font_is_optional_and_parses_when_present() {
        if let Some(font) = system_font() {
            assert!(font.units_per_em() > 0);
            assert!(font.advance('A', 16.0) > 0.0);
            let _ = font.rasterize('A', 16.0);
        }
    }

    #[test]
    fn system_glyph_bitmaps_are_bounded() {
        // Guards against coordinate-decoding bugs that would explode a glyph's
        // bounding box and make rasterisation effectively hang.
        let Some(font) = system_font() else {
            return;
        };
        for character in ' '..='~' {
            for size in [12.0f32, 16.0, 24.0, 32.0] {
                if let Some(bitmap) = font.rasterize(character, size) {
                    assert!(
                        bitmap.width <= 64 && bitmap.height <= 64,
                        "glyph {character:?} at {size}px rasterised to {}x{}",
                        bitmap.width,
                        bitmap.height
                    );
                }
            }
        }
    }
}
