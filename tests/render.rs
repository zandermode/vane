//! End-to-end Phase 1 render test against `fixtures/minimal.html`.

use vantheor_browser::{RenderResult, render_source};
use vhe_html::{NodeData, NodeId};
use vhe_layout::{Flow, Layout, LayoutBox};
use vhe_paint::PaintCommand;
use vhe_style::Color;

const PAGE: &str = include_str!("../fixtures/minimal.html");

fn render(width: u32, height: u32) -> RenderResult {
    render_source(PAGE, "", width, height)
}

fn find_box_by_node(layout: &Layout, node: NodeId) -> Option<&LayoutBox> {
    fn walk(layout_box: &LayoutBox, node: NodeId) -> Option<&LayoutBox> {
        if layout_box.node == Some(node) {
            return Some(layout_box);
        }
        for flow in &layout_box.flow {
            if let Flow::Block(child) = flow {
                if let Some(found) = walk(child, node) {
                    return Some(found);
                }
            }
        }
        for positioned in &layout_box.positioned {
            if let Some(found) = walk(positioned, node) {
                return Some(found);
            }
        }
        None
    }
    layout.root.as_ref().and_then(|root| walk(root, node))
}

fn find_element_with_class(result: &RenderResult, tag: &str, class: &str) -> NodeId {
    result
        .document
        .find(|node| {
            matches!(
                &node.data,
                NodeData::Element { tag_name, attributes }
                    if tag_name == tag
                        && attributes.iter().any(|attribute| {
                            attribute.name == "class"
                                && attribute.value.split_whitespace().any(|token| token == class)
                        })
            )
        })
        .expect("element with class should exist")
}

fn canvas_contains(result: &RenderResult, color: Color) -> bool {
    let target = [color.r, color.g, color.b];
    (0..result.canvas.height())
        .any(|y| (0..result.canvas.width()).any(|x| result.canvas.pixel(x, y) == Some(target)))
}

#[test]
fn parses_expected_elements() {
    let result = render(800, 600);
    assert!(
        result.element_count() >= 15,
        "elements: {}",
        result.element_count()
    );
    for tag in [
        "html", "body", "h1", "h2", "h3", "p", "div", "span", "a", "img",
    ] {
        assert!(
            !result.document.find_elements(tag).is_empty(),
            "missing <{tag}>"
        );
    }
    assert!(result.document.title().is_some());
    assert_eq!(result.skipped_at_rules, 0);
}

#[test]
fn card_box_uses_border_box_width() {
    let result = render(800, 600);
    let card = find_element_with_class(&result, "div", "card");
    let layout_box = find_box_by_node(&result.layout, card).expect("card layout box");
    // body content starts at x=8, card margin-left 10, width 220 + padding 16 + border 4.
    assert!(
        (layout_box.rect.x - 18.0).abs() < 0.01,
        "x={}",
        layout_box.rect.x
    );
    assert!(
        (layout_box.rect.width - 240.0).abs() < 0.01,
        "width={}",
        layout_box.rect.width
    );
    assert_eq!(layout_box.background_color, Color::rgb(240, 244, 255));
    assert_eq!(layout_box.border_color, Color::rgb(51, 85, 170));
}

#[test]
fn fixed_box_honours_explicit_size() {
    let result = render(800, 600);
    let fixed = result.document.get_element_by_id("fixed").expect("#fixed");
    let layout_box = find_box_by_node(&result.layout, fixed).expect("#fixed layout box");
    // width 160 + padding 12 + border 6 == 178, height 40 + padding 12 + border 6 == 58.
    assert!(
        (layout_box.rect.width - 178.0).abs() < 0.01,
        "w={}",
        layout_box.rect.width
    );
    assert!(
        (layout_box.rect.height - 58.0).abs() < 0.01,
        "h={}",
        layout_box.rect.height
    );
}

#[test]
fn paint_list_covers_text_image_and_background() {
    let result = render(800, 600);
    let has_text = result
        .commands
        .iter()
        .any(|command| matches!(command, PaintCommand::FillText { .. }));
    let has_image = result
        .commands
        .iter()
        .any(|command| matches!(command, PaintCommand::ImagePlaceholder { .. }));
    let has_card_bg = result.commands.iter().any(|command| {
        matches!(command, PaintCommand::FillRect { color, .. }
            if *color == Color::rgb(240, 244, 255))
    });
    assert!(has_text, "expected text commands");
    assert!(has_image, "expected image placeholder command");
    assert!(has_card_bg, "expected card background fill");
}

#[test]
fn raster_reflects_layout() {
    let result = render(800, 600);
    assert!(result.canvas.width() == 800);
    assert!(result.canvas.height() >= 600);
    assert!(
        canvas_contains(&result, Color::rgb(240, 244, 255)),
        "card background should be rasterised"
    );
    assert!(
        canvas_contains(&result, Color::rgb(200, 200, 200)),
        "image placeholder fill should be rasterised"
    );
    let non_white = (0..result.canvas.height()).any(|y| {
        (0..result.canvas.width()).any(|x| result.canvas.pixel(x, y) != Some([255, 255, 255]))
    });
    assert!(non_white, "canvas should not be entirely white");
}

#[test]
fn rendering_is_deterministic_and_emits_ppm() {
    let first = render(800, 600);
    let second = render(800, 600);
    assert_eq!(first.canvas.checksum(), second.canvas.checksum());

    let ppm = first.canvas.to_ppm();
    assert!(ppm.starts_with(b"P6\n"));
    let header = format!("P6\n{} {}\n255\n", 800, first.canvas.height());
    assert!(ppm.starts_with(header.as_bytes()));
    assert_eq!(
        ppm.len(),
        header.len() + (first.canvas.width() * first.canvas.height() * 3) as usize
    );
}

#[test]
fn flex_row_distributes_free_space_by_grow() {
    let page = r#"<body style="margin:0">
        <div style="display:flex; width:300px; height:40px">
            <div style="flex:1; height:20px"></div>
            <div style="flex:1; height:20px"></div>
        </div>
    </body>"#;
    let result = render_source(page, "", 400, 200);
    let divs = result.document.find_elements("div");
    // divs[0] is the flex container, divs[1..3] are the items.
    let first = find_box_by_node(&result.layout, divs[1]).expect("first item");
    let second = find_box_by_node(&result.layout, divs[2]).expect("second item");
    assert!((first.rect.x - 0.0).abs() < 0.01, "x={}", first.rect.x);
    assert!(
        (first.rect.width - 150.0).abs() < 0.01,
        "w={}",
        first.rect.width
    );
    assert!((second.rect.x - 150.0).abs() < 0.01, "x={}", second.rect.x);
    assert!(
        (second.rect.width - 150.0).abs() < 0.01,
        "w={}",
        second.rect.width
    );
    assert!(
        (first.rect.height - 20.0).abs() < 0.01,
        "h={}",
        first.rect.height
    );
}

#[test]
fn flex_row_justify_content_center() {
    let page = r#"<body style="margin:0">
        <div style="display:flex; justify-content:center; width:300px; height:40px">
            <div style="width:50px; height:20px"></div>
            <div style="width:50px; height:20px"></div>
        </div>
    </body>"#;
    let result = render_source(page, "", 400, 200);
    let divs = result.document.find_elements("div");
    let first = find_box_by_node(&result.layout, divs[1]).expect("first item");
    let second = find_box_by_node(&result.layout, divs[2]).expect("second item");
    assert!((first.rect.x - 100.0).abs() < 0.01, "x={}", first.rect.x);
    assert!((second.rect.x - 150.0).abs() < 0.01, "x={}", second.rect.x);
}

#[test]
fn flex_column_stacks_items() {
    let page = r#"<body style="margin:0">
        <div style="display:flex; flex-direction:column; width:100px; height:200px">
            <div style="height:50px"></div>
            <div style="height:50px"></div>
        </div>
    </body>"#;
    let result = render_source(page, "", 400, 300);
    let divs = result.document.find_elements("div");
    let first = find_box_by_node(&result.layout, divs[1]).expect("first item");
    let second = find_box_by_node(&result.layout, divs[2]).expect("second item");
    assert!((first.rect.y - 0.0).abs() < 0.01, "y={}", first.rect.y);
    assert!((second.rect.y - 50.0).abs() < 0.01, "y={}", second.rect.y);
    assert!(
        (first.rect.width - 100.0).abs() < 0.01,
        "w={}",
        first.rect.width
    );
    assert!(
        (second.rect.width - 100.0).abs() < 0.01,
        "w={}",
        second.rect.width
    );
}

#[test]
fn opacity_scales_painted_alpha() {
    let page = r#"<body style="margin:0">
        <div style="width:100px; height:40px; background:#ff0000; opacity:0.5"></div>
    </body>"#;
    let result = render_source(page, "", 200, 100);
    let faded = result.commands.iter().find_map(|command| match command {
        PaintCommand::FillRect { color, .. } if color.r == 255 && color.g == 0 && color.b == 0 => {
            Some(*color)
        }
        _ => None,
    });
    let color = faded.expect("red background fill");
    assert!((color.a as i32 - 128).abs() <= 2, "alpha={}", color.a);
}

#[test]
fn transform_translate_and_scale_apply_to_painting() {
    let translated = render_source(
        r#"<body style="margin:0">
            <div style="width:100px; height:40px; background:#00ff00; transform:translateX(10px)"></div>
        </body>"#,
        "",
        300,
        100,
    );
    let rect = translated
        .commands
        .iter()
        .find_map(|command| match command {
            PaintCommand::FillRect { rect, color }
                if color.r == 0 && color.g == 255 && color.b == 0 =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .expect("green fill");
    assert!((rect.x - 10.0).abs() < 0.01, "x={}", rect.x);
    assert!((rect.width - 100.0).abs() < 0.01, "w={}", rect.width);

    let scaled = render_source(
        r#"<body style="margin:0">
            <div style="width:100px; height:40px; background:#0000ff; transform:scale(2)"></div>
        </body>"#,
        "",
        400,
        200,
    );
    let rect = scaled
        .commands
        .iter()
        .find_map(|command| match command {
            PaintCommand::FillRect { rect, color }
                if color.r == 0 && color.g == 0 && color.b == 255 =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .expect("blue fill");
    assert!((rect.width - 200.0).abs() < 0.01, "w={}", rect.width);
    assert!((rect.height - 80.0).abs() < 0.01, "h={}", rect.height);
}

#[test]
fn table_places_cells_in_rows_and_columns() {
    let page = r#"<body style="margin:0">
        <table style="width:300px">
            <tr><td>A</td><td>B</td></tr>
            <tr><td>C</td><td>D</td></tr>
        </table>
    </body>"#;
    let result = render_source(page, "", 400, 300);
    let cells = result.document.find_elements("td");
    assert_eq!(cells.len(), 4);
    let boxes: Vec<_> = cells
        .iter()
        .map(|node| find_box_by_node(&result.layout, *node).expect("td box"))
        .collect();
    let first_row_y = boxes[0].rect.y;
    let second_row_y = boxes[2].rect.y;
    assert!(second_row_y > first_row_y, "rows should stack");
    assert!(
        (boxes[0].rect.x - 0.0).abs() < 0.01,
        "x={}",
        boxes[0].rect.x
    );
    assert!(
        (boxes[1].rect.x - boxes[0].rect.width).abs() < 0.01,
        "second column starts after the first"
    );
    let total = boxes[0].rect.width + boxes[1].rect.width;
    assert!((total - 300.0).abs() < 0.5, "total={total}");
    // Row wrappers must exist and contain the cell boxes.
    let rows = result.document.find_elements("tr");
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert!(find_box_by_node(&result.layout, row).is_some());
    }
}
