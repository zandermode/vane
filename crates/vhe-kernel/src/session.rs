//! Retained render session.
//!
//! A session keeps the parsed document, the computed styles and the layout tree
//! alive between frames. Mutating the document records dirty nodes;
//! [`RenderSession::refresh`] restyles only the dirty subtrees and re-lays out
//! only the affected blocks, then repaints.
//!
//! The raster step is damage-based: unchanged refresh calls reuse the canvas,
//! and a refresh with dirty nodes clears and replays only the reported damage
//! rectangles. A full repaint still runs when layout falls back to a full pass,
//! the canvas height changes, or the damage list is empty.

use std::cell::{Ref, RefMut};
use std::rc::Rc;

use vhe_html::Document;
use vhe_layout::{IncrementalStats, Layout, Rect, relayout_dirty};
use vhe_paint::{Canvas, PaintCommand, build_paint_list};
use vhe_style::{Color, ComputedStyle};

use crate::{MAX_CANVAS_PIXELS, MAX_VIEWPORT_DIMENSION};

/// Result of one incremental refresh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RefreshStats {
    /// Nodes reported dirty since the previous refresh.
    pub dirty_nodes: usize,
    /// Style nodes recomputed (the dirty roots plus their descendants).
    pub restyled_nodes: usize,
    /// Layout work and damage regions.
    pub layout: IncrementalStats,
    /// Pixels rasterised by this refresh (damage area, or the whole canvas).
    pub pixels_repainted: u64,
    /// The refresh discarded the retained canvas and rasterised everything.
    pub full_raster: bool,
}

impl RefreshStats {
    /// Regions that need repainting, or an empty slice when nothing changed.
    pub fn damage(&self) -> &[Rect] {
        &self.layout.damage
    }
}

/// A document that is styled, laid out and rasterised in place.
pub struct RenderSession {
    document: Rc<std::cell::RefCell<Document>>,
    stylesheet: vhe_css::StyleSheet,
    styles: Vec<ComputedStyle>,
    layout: Layout,
    commands: Vec<PaintCommand>,
    canvas: Canvas,
    width: u32,
    height: u32,
}

impl RenderSession {
    /// Applies the document's `<style>` blocks plus `extra_css` and performs a
    /// full first layout and raster at `width` × `height`.
    pub fn new(source: &str, extra_css: &str, width: u32, height: u32) -> Self {
        let width = width.clamp(1, MAX_VIEWPORT_DIMENSION);
        let height = height.clamp(1, MAX_VIEWPORT_DIMENSION);
        let document = vhe_html::parse(source);
        let mut author_css = String::new();
        for style_node in document.find_elements("style") {
            author_css.push_str(&document.text_content(style_node));
            author_css.push('\n');
        }
        author_css.push_str(extra_css);
        let stylesheet = vhe_css::parse_stylesheet(&author_css);
        let styles = vhe_style::compute_styles(&document, &stylesheet);
        let layout = vhe_layout::layout_document(&document, &styles, width as f32, height as f32);
        let document = Rc::new(std::cell::RefCell::new(document));
        let mut session = Self {
            document,
            stylesheet,
            styles,
            layout,
            commands: Vec::new(),
            canvas: Canvas::new(width, height),
            width,
            height,
        };
        session.repaint_full();
        session
    }

    pub fn document(&self) -> Ref<'_, Document> {
        self.document.borrow()
    }

    /// Mutating through this accessor requires calling
    /// [`Document::mark_dirty`] for direct node writes; helpers on `Document`
    /// and the JS DOM mark dirty nodes automatically.
    pub fn document_mut(&mut self) -> RefMut<'_, Document> {
        self.document.borrow_mut()
    }

    /// Builds a JS engine bound to the session document. Scripts mutate the
    /// live tree and dirty exactly the nodes they touch.
    pub fn script_engine(&self) -> vhe_js::Engine {
        vhe_js::Engine::with_document(Rc::clone(&self.document))
    }

    /// Replaces the viewport size and forces a full re-layout on next refresh.
    pub fn set_viewport(&mut self, width: u32, height: u32) {
        let width = width.clamp(1, MAX_VIEWPORT_DIMENSION);
        let height = height.clamp(1, MAX_VIEWPORT_DIMENSION);
        if width == self.width && height == self.height {
            return;
        }
        self.width = width;
        self.height = height;
        let document = self.document.borrow();
        self.layout =
            vhe_layout::layout_document(&document, &self.styles, width as f32, height as f32);
        drop(document);
        self.repaint_full();
    }

    /// Restyles dirty subtrees, incrementally re-lays them out and repaints.
    pub fn refresh(&mut self) -> RefreshStats {
        let dirty = self.document.borrow_mut().take_dirty();
        if dirty.is_empty() {
            let document = self.document.borrow();
            let layout = relayout_dirty(&mut self.layout, &document, &self.styles, &[]);
            return RefreshStats {
                layout,
                ..RefreshStats::default()
            };
        }
        let restyled_nodes = {
            let document = self.document.borrow();
            vhe_style::restyle_roots(&document, &self.stylesheet, &mut self.styles, &dirty);
            subtree_size(&document, &dirty)
        };
        let layout = {
            let document = self.document.borrow();
            relayout_dirty(&mut self.layout, &document, &self.styles, &dirty)
        };
        let (pixels_repainted, full_raster) =
            self.repaint_damage(&layout.damage, layout.full_layout);
        RefreshStats {
            dirty_nodes: dirty.len(),
            restyled_nodes,
            layout,
            pixels_repainted,
            full_raster,
        }
    }

    pub fn canvas(&self) -> &Canvas {
        &self.canvas
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn styles(&self) -> &[ComputedStyle] {
        &self.styles
    }

    pub fn commands(&self) -> &[PaintCommand] {
        &self.commands
    }

    fn repaint_full(&mut self) {
        let canvas_height = self.canvas_height();
        self.commands = build_paint_list(&self.layout);
        let mut canvas = Canvas::new(self.width, canvas_height);
        if let Some(font) = vhe_text::default_font() {
            canvas.set_font(font);
        }
        canvas.execute(&self.commands);
        self.canvas = canvas;
    }

    /// Rasterises only `damage`, or falls back to a full frame when the
    /// retained canvas cannot be reused.
    fn repaint_damage(&mut self, damage: &[Rect], full_layout: bool) -> (u64, bool) {
        let canvas_height = self.canvas_height();
        self.commands = build_paint_list(&self.layout);
        if full_layout || damage.is_empty() || canvas_height != self.canvas.height() {
            let mut canvas = Canvas::new(self.width, canvas_height);
            if let Some(font) = vhe_text::default_font() {
                canvas.set_font(font);
            }
            canvas.execute(&self.commands);
            self.canvas = canvas;
            return (u64::from(self.width) * u64::from(canvas_height), true);
        }
        let mut repainted = 0u64;
        for rect in damage {
            // Expand by one pixel so rounding and anti-aliasing at the edges of
            // a re-laid box never leave stale coverage behind.
            let rect = Rect::new(
                rect.x - 1.0,
                rect.y - 1.0,
                rect.width + 2.0,
                rect.height + 2.0,
            );
            let Some(rect) = clamp_rect(rect, self.width, canvas_height) else {
                continue;
            };
            self.canvas.clear_rect(rect, Color::rgb(255, 255, 255));
            self.canvas.execute_clipped(&self.commands, rect);
            repainted += (rect.width.ceil() as u64) * (rect.height.ceil() as u64);
        }
        (repainted, false)
    }

    fn canvas_height(&self) -> u32 {
        let content_height = self.layout.content_bottom().ceil() as u32;
        let max_height = (MAX_CANVAS_PIXELS / u64::from(self.width)).max(1) as u32;
        self.height
            .max(content_height.max(1))
            .min(max_height.max(1))
    }
}

/// Clamps a paint-space rectangle to the canvas, returning `None` when it is
/// empty or entirely outside.
fn clamp_rect(rect: Rect, width: u32, height: u32) -> Option<Rect> {
    let left = rect.x.max(0.0);
    let top = rect.y.max(0.0);
    let right = (rect.x + rect.width).min(width as f32);
    let bottom = (rect.y + rect.height).min(height as f32);
    if right <= left || bottom <= top {
        return None;
    }
    Some(Rect::new(left, top, right - left, bottom - top))
}

fn subtree_size(document: &Document, roots: &[vhe_html::NodeId]) -> usize {
    fn walk(document: &Document, node: vhe_html::NodeId) -> usize {
        1 + document
            .children(node)
            .iter()
            .map(|child| walk(document, *child))
            .sum::<usize>()
    }
    roots.iter().map(|root| walk(document, *root)).sum()
}

#[cfg(test)]
mod tests {
    use super::RenderSession;
    use vhe_paint::Canvas;

    const PAGE: &str =
        "<html><body><div><p>one</p><p>two</p></div><div><p>three</p></div></body></html>";

    #[test]
    fn refresh_without_mutations_is_a_no_op() {
        let mut session = RenderSession::new(PAGE, "", 640, 480);
        let stats = session.refresh();
        assert_eq!(stats.dirty_nodes, 0);
        assert_eq!(stats.layout.relaid_blocks, 0);
        assert!(stats.damage().is_empty());
        assert!(stats.layout.total_boxes > 0);
    }

    #[test]
    fn mutating_one_paragraph_relayouts_a_fraction_of_the_tree() {
        let mut session = RenderSession::new(PAGE, "", 640, 480);
        let before = session.canvas().checksum();
        let paragraph = {
            let document = session.document();
            document.find_elements("p")[1]
        };
        {
            let mut document = session.document_mut();
            let text = document.children(paragraph)[0];
            document.node_mut(text).data = vhe_html::NodeData::Text {
                data: "two is now a considerably longer paragraph".to_owned(),
            };
            document.mark_dirty(paragraph);
        }
        let stats = session.refresh();
        assert_eq!(stats.dirty_nodes, 1);
        assert!(!stats.layout.full_layout);
        assert!(stats.restyled_nodes >= 1);
        assert!(stats.layout.relaid_boxes < stats.layout.total_boxes);
        assert!(!stats.damage().is_empty());
        assert_ne!(before, session.canvas().checksum());
    }

    #[test]
    fn style_change_restyles_only_the_dirty_subtree() {
        let mut session = RenderSession::new(PAGE, "", 640, 480);
        let first = {
            let document = session.document();
            document.find_elements("p")[0]
        };
        {
            let mut document = session.document_mut();
            document.set_attribute(first, "style", "font-size: 28px".to_owned());
        }
        let stats = session.refresh();
        assert_eq!(stats.dirty_nodes, 1);
        assert!(stats.restyled_nodes >= 1);
        assert!(stats.layout.relaid_blocks >= 1);
    }

    #[test]
    fn incremental_raster_matches_a_full_raster() {
        let mut session = RenderSession::new(PAGE, "body { background: #fff }", 320, 240);
        let paragraph = {
            let document = session.document();
            document.find_elements("p")[1]
        };
        {
            let mut document = session.document_mut();
            document.set_attribute(
                paragraph,
                "style",
                "color: #c00; padding: 3px; font-size: 20px".to_owned(),
            );
        }
        let stats = session.refresh();
        assert!(!stats.full_raster);
        assert!(stats.pixels_repainted > 0);
        let total = u64::from(session.canvas().width()) * u64::from(session.canvas().height());
        assert!(stats.pixels_repainted < total);

        let mut expected = Canvas::new(session.canvas().width(), session.canvas().height());
        if let Some(font) = vhe_text::default_font() {
            expected.set_font(font);
        }
        expected.execute(session.commands());
        assert_eq!(session.canvas().pixels(), expected.pixels());
    }

    #[test]
    fn height_change_falls_back_to_a_full_raster() {
        let mut session = RenderSession::new("<body><p>one</p></body>", "", 200, 80);
        let paragraph = {
            let document = session.document();
            document.find_elements("p")[0]
        };
        {
            let mut document = session.document_mut();
            document.set_attribute(paragraph, "style", "height: 160px".to_owned());
        }
        let stats = session.refresh();
        assert!(stats.full_raster);
        assert!(stats.pixels_repainted > 0);
    }
}
