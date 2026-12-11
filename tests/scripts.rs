//! End-to-end Phase 4 test: inline scripts mutate the DOM before layout.

use vantheor_browser::render_source_with_scripts;
use vhe_paint::PaintCommand;

const PAGE: &str = r#"<html><head><style>
    body { margin: 0 }
    .box { width: 100px; height: 40px; background: #ff0000 }
</style></head><body>
<div id="root"></div>
<script>
    const root = document.getElementById('root');
    const box = document.createElement('div');
    box.className = 'box';
    box.id = 'box';
    root.appendChild(box);
    root.setAttribute('data-ready', 'yes');
    console.log('ready', root.children.length);
</script>
</body></html>"#;

#[test]
fn inline_scripts_mutate_dom_before_layout() {
    let result = render_source_with_scripts(PAGE, "", 300, 200);
    assert!(result.js_error.is_none(), "js error: {:?}", result.js_error);
    assert_eq!(result.js_output, "ready 1\n");

    let box_node = result.document.get_element_by_id("box").expect("#box");
    assert_eq!(
        result.document.attribute(box_node, "class"),
        Some("box"),
        "className should become a class attribute"
    );
    let root = result.document.get_element_by_id("root").expect("#root");
    assert_eq!(result.document.attribute(root, "data-ready"), Some("yes"));

    let has_red_fill = result.commands.iter().any(|command| {
        matches!(
            command,
            PaintCommand::FillRect { color, .. }
                if color.r == 255 && color.g == 0 && color.b == 0
        )
    });
    assert!(has_red_fill, "script-inserted box should be painted");
}

#[test]
fn script_errors_are_reported_without_aborting_render() {
    let source = r#"<body><p id="p">still here</p>
<script>missingFunction();</script></body>"#;
    let result = render_source_with_scripts(source, "", 200, 100);
    let error = result.js_error.expect("script error");
    assert!(
        error.contains("missingFunction"),
        "unexpected error: {error}"
    );
    assert!(
        result
            .document
            .get_element_by_id("p")
            .is_some_and(|node| result.document.text_content(node) == "still here")
    );
    assert!(!result.commands.is_empty());
}

#[test]
fn script_blocks_run_in_document_order() {
    let source = r#"<body>
<script>console.log('first');</script>
<script>console.log('second');</script>
</body>"#;
    let result = render_source_with_scripts(source, "", 200, 100);
    assert!(result.js_error.is_none());
    assert_eq!(result.js_output, "first\nsecond\n");
}
