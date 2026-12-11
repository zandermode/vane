//! Vantheor Browser - Phase 1 render pipeline.
//!
//! Wires the Vantheor Web Engine crates into one deterministic pipeline:
//! HTML parse -> author stylesheet -> cascade -> layout -> paint -> CPU raster.
//! `render_source_with_scripts` additionally executes inline `<script>` blocks
//! against the parsed DOM before the cascade runs. Rendering is bounded by
//! explicit budgets so hostile or accidental input cannot allocate unbounded
//! raster memory. See `COMPATIBILITY.md` and `ARCHITECTURE.md`.

use std::cell::RefCell;
use std::rc::Rc;

use vhe_html::Document;
use vhe_layout::Layout;
use vhe_paint::{Canvas, PaintCommand, build_paint_list};
use vhe_style::ComputedStyle;

pub use vhe_kernel::{MAX_CANVAS_PIXELS, MAX_VIEWPORT_DIMENSION, session};
pub use vhe_kernel::{RefreshStats, RenderSession};

/// Everything produced by rendering one document.
pub struct RenderResult {
    pub document: Document,
    pub author_css: String,
    pub skipped_at_rules: usize,
    pub rule_count: usize,
    pub styles: Vec<ComputedStyle>,
    pub layout: Layout,
    pub commands: Vec<PaintCommand>,
    pub canvas: Canvas,
    /// Captured `console.log` output from inline scripts.
    pub js_output: String,
    /// First script error, when a script failed to parse or run.
    pub js_error: Option<String>,
}

impl RenderResult {
    pub fn element_count(&self) -> usize {
        (0..self.document.len())
            .filter(|id| self.document.tag_name(*id).is_some())
            .count()
    }
}

/// Parses `source`, applies the user-agent plus `<style>`/`extra_css`, lays the
/// document out at `width` and rasterises it into a canvas at least `height`
/// tall (grown to fit the laid-out content). Inline scripts are not executed;
/// use [`render_source_with_scripts`] for that.
pub fn render_source(source: &str, extra_css: &str, width: u32, height: u32) -> RenderResult {
    render_document(
        vhe_html::parse(source),
        extra_css,
        width,
        height,
        String::new(),
        None,
    )
}

/// Like [`render_source`], but first runs every inline `<script>` in document
/// order against the live DOM, then flushes queued animation-frame callbacks.
/// The mutated DOM is what gets styled, laid out and painted.
pub fn render_source_with_scripts(
    source: &str,
    extra_css: &str,
    width: u32,
    height: u32,
) -> RenderResult {
    let shared = Rc::new(RefCell::new(vhe_html::parse(source)));

    let scripts: Vec<String> = {
        let document = shared.borrow();
        document
            .find_elements("script")
            .into_iter()
            .filter(|node| document.attribute(*node, "src").is_none())
            .map(|node| document.text_content(node))
            .collect()
    };

    let mut engine = vhe_js::Engine::with_document(shared.clone());
    let mut js_error = None;
    for script in &scripts {
        if let Err(error) = engine.eval(script) {
            js_error = Some(error.to_string());
            break;
        }
    }
    if js_error.is_none() {
        if let Err(error) = engine.run_animation_frames() {
            js_error = Some(error.to_string());
        }
    }
    let js_output = engine.take_output();
    drop(engine);

    let document = Rc::try_unwrap(shared)
        .unwrap_or_else(|_| panic!("document is still shared after the script engine was dropped"))
        .into_inner();
    render_document(document, extra_css, width, height, js_output, js_error)
}

fn render_document(
    document: Document,
    extra_css: &str,
    width: u32,
    height: u32,
    js_output: String,
    js_error: Option<String>,
) -> RenderResult {
    let width = width.clamp(1, MAX_VIEWPORT_DIMENSION);
    let height = height.clamp(1, MAX_VIEWPORT_DIMENSION);

    let mut author_css = String::new();
    for style_node in document.find_elements("style") {
        author_css.push_str(&document.text_content(style_node));
        author_css.push('\n');
    }
    author_css.push_str(extra_css);

    let stylesheet = vhe_css::parse_stylesheet(&author_css);
    let rule_count = stylesheet.rules.len();
    let skipped_at_rules = stylesheet.skipped_at_rules;
    let styles = vhe_style::compute_styles(&document, &stylesheet);

    let layout = vhe_layout::layout_document(&document, &styles, width as f32, height as f32);
    let content_height = layout.content_bottom().ceil() as u32;
    // Bound the canvas so a tall document cannot allocate arbitrary memory.
    let max_canvas_height = (MAX_CANVAS_PIXELS / u64::from(width)).max(1) as u32;
    let canvas_height = height
        .max(content_height.max(1))
        .min(max_canvas_height.max(1));

    let commands = build_paint_list(&layout);
    let mut canvas = Canvas::new(width, canvas_height);
    if let Some(font) = vhe_text::default_font() {
        canvas.set_font(font);
    }
    canvas.execute(&commands);

    RenderResult {
        document,
        author_css,
        skipped_at_rules,
        rule_count,
        styles,
        layout,
        commands,
        canvas,
        js_output,
        js_error,
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_CANVAS_PIXELS, MAX_VIEWPORT_DIMENSION, render_source};

    #[test]
    fn oversized_viewports_are_clamped_to_the_budget() {
        let result = render_source("<p>hi</p>", "", 200, 100_000);
        assert_eq!(result.canvas.width(), 200);
        assert_eq!(result.canvas.height(), MAX_VIEWPORT_DIMENSION);
        let pixels = u64::from(result.canvas.width()) * u64::from(result.canvas.height());
        assert!(pixels <= MAX_CANVAS_PIXELS);
    }
}
