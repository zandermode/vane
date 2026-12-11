//! Simplified HTML tree builder for Phase 1.
//!
//! The builder always materialises `html`, `head` and `body`, routes head
//! elements into `head`, applies a small set of implied end tags (`p`, `li`,
//! `dt`, `dd`) and ignores void-element end tags. It deliberately avoids
//! claiming the full HTML5 tree-construction algorithm.

use crate::dom::{Attribute, Document, NodeData, NodeId};
use crate::tokenizer::{Token, Tokenizer};

const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

const HEAD_ELEMENTS: &[&str] = &["title", "style", "meta", "link", "base", "noscript"];

const BLOCK_ELEMENTS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "details",
    "dialog",
    "div",
    "dl",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "ul",
];

/// Parses a complete HTML document.
pub fn parse(input: &str) -> Document {
    let mut document = TreeBuilder::new().run(Tokenizer::new(input).tokenize());
    // Construction goes through the same mutation helpers as later edits; the
    // initial tree is fully laid out by the caller, so it starts clean.
    document.take_dirty();
    document
}

fn is_void(name: &str) -> bool {
    VOID_ELEMENTS.contains(&name)
}

struct TreeBuilder {
    document: Document,
    html: NodeId,
    head: NodeId,
    body: NodeId,
    stack: Vec<NodeId>,
    in_head: bool,
}

impl TreeBuilder {
    fn new() -> Self {
        let mut document = Document::new();
        let root = document.root();
        let html = document.create(NodeData::Element {
            tag_name: "html".to_owned(),
            attributes: Vec::new(),
        });
        document.append_child(root, html);
        let head = document.create(NodeData::Element {
            tag_name: "head".to_owned(),
            attributes: Vec::new(),
        });
        document.append_child(html, head);
        let body = document.create(NodeData::Element {
            tag_name: "body".to_owned(),
            attributes: Vec::new(),
        });
        document.append_child(html, body);
        Self {
            document,
            html,
            head,
            body,
            stack: vec![html],
            in_head: true,
        }
    }

    fn run(mut self, tokens: Vec<Token>) -> Document {
        for token in tokens {
            match token {
                Token::Doctype { name } => self.document.set_doctype(name),
                Token::Comment(data) => {
                    let parent = self.current();
                    let node = self.document.create(NodeData::Comment { data });
                    self.document.append_child(parent, node);
                }
                Token::Characters(data) => self.insert_text(&data),
                Token::StartTag {
                    name,
                    attributes,
                    self_closing,
                } => self.start_tag(name, attributes, self_closing),
                Token::EndTag { name } => self.end_tag(&name),
                Token::Eof => {}
            }
        }
        self.document
    }

    fn current(&self) -> NodeId {
        *self.stack.last().expect("the html element is always open")
    }

    fn create_element(&mut self, tag_name: String, attributes: Vec<Attribute>) -> NodeId {
        self.document.create(NodeData::Element {
            tag_name,
            attributes,
        })
    }

    fn merge_attributes(&mut self, id: NodeId, attributes: Vec<Attribute>) {
        for attribute in attributes {
            if self.document.attribute(id, &attribute.name).is_none() {
                self.document
                    .set_attribute(id, &attribute.name, attribute.value);
            }
        }
    }

    fn insert_text(&mut self, data: &str) {
        if self.in_head && self.current() == self.head {
            if data.trim().is_empty() {
                return;
            }
            self.enter_body();
        }
        if data.is_empty() {
            return;
        }
        let parent = self.current();
        if let Some(last) = self.document.children(parent).last().copied() {
            if let NodeData::Text { data: existing } = &mut self.document.node_mut(last).data {
                existing.push_str(data);
                return;
            }
        }
        let node = self.document.create(NodeData::Text {
            data: data.to_owned(),
        });
        self.document.append_child(parent, node);
    }

    fn enter_body(&mut self) {
        if self.in_head {
            self.in_head = false;
            self.stack.truncate(1);
            self.stack.push(self.body);
        } else if !self.stack.contains(&self.body) {
            self.stack.truncate(1);
            self.stack.push(self.body);
        }
    }

    fn start_tag(&mut self, name: String, attributes: Vec<Attribute>, self_closing: bool) {
        match name.as_str() {
            "html" => {
                self.merge_attributes(self.html, attributes);
                return;
            }
            "head" => {
                self.merge_attributes(self.head, attributes);
                self.in_head = true;
                self.stack.truncate(1);
                self.stack.push(self.head);
                return;
            }
            "body" => {
                self.enter_body();
                self.merge_attributes(self.body, attributes);
                self.stack.truncate(1);
                self.stack.push(self.body);
                return;
            }
            _ => {}
        }

        if self.in_head && HEAD_ELEMENTS.contains(&name.as_str()) {
            let node = self.create_element(name.clone(), attributes);
            self.document.append_child(self.head, node);
            if !is_void(&name) && !self_closing {
                self.stack.push(node);
            }
            return;
        }

        self.enter_body();
        self.auto_close(&name);
        let node = self.create_element(name.clone(), attributes);
        let parent = self.current();
        self.document.append_child(parent, node);
        if !is_void(&name) && !self_closing {
            self.stack.push(node);
        }
    }

    fn auto_close(&mut self, name: &str) {
        if BLOCK_ELEMENTS.contains(&name) && self.document.tag_name(self.current()) == Some("p") {
            self.stack.pop();
        }
        if name == "li" {
            self.close_open("li");
        }
        if name == "dt" || name == "dd" {
            self.close_open("dt");
            self.close_open("dd");
        }
    }

    fn close_open(&mut self, tag: &str) {
        if let Some(index) = self
            .stack
            .iter()
            .rposition(|id| self.document.tag_name(*id) == Some(tag))
        {
            if index > 0 {
                self.stack.truncate(index);
            }
        }
    }

    fn end_tag(&mut self, name: &str) {
        if name == "head" {
            self.in_head = false;
            self.stack.truncate(1);
            self.stack.push(self.body);
            return;
        }
        if name == "html" || name == "body" {
            self.stack.truncate(1);
            self.stack.push(self.body);
            return;
        }
        if is_void(name) {
            return;
        }
        if let Some(index) = self
            .stack
            .iter()
            .rposition(|id| self.document.tag_name(*id) == Some(name))
        {
            if index > 0 {
                self.stack.truncate(index);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body_children(document: &Document) -> Vec<String> {
        let body = document.find_elements("body")[0];
        document
            .children(body)
            .iter()
            .filter_map(|id| document.tag_name(*id).map(str::to_owned))
            .collect()
    }

    #[test]
    fn builds_head_and_body_structure() {
        let document = parse(
            "<!DOCTYPE html><html><head><title>T</title></head><body><h1>Hello</h1><p>World</p></body></html>",
        );
        assert_eq!(document.doctype(), Some("html"));
        assert_eq!(document.title().as_deref(), Some("T"));
        assert_eq!(body_children(&document), vec!["h1", "p"]);
        let h1 = document.find_elements("h1")[0];
        assert_eq!(document.text_content(h1), "Hello");
    }

    #[test]
    fn creates_implicit_html_head_and_body_for_fragments() {
        let document = parse("<div id='box'>text</div>");
        assert_eq!(document.find_elements("html").len(), 1);
        assert_eq!(document.find_elements("head").len(), 1);
        assert_eq!(document.find_elements("body").len(), 1);
        let box_id = document.get_element_by_id("box").expect("box exists");
        assert_eq!(document.text_content(box_id), "text");
        assert_eq!(body_children(&document), vec!["div"]);
    }

    #[test]
    fn applies_implied_paragraph_end_tag() {
        let document = parse("<p>first<p>second");
        let paragraphs = document.find_elements("p");
        assert_eq!(paragraphs.len(), 2);
        assert_eq!(
            document.parent(paragraphs[0]),
            document.parent(paragraphs[1])
        );
        assert_eq!(document.text_content(paragraphs[0]), "first");
        assert_eq!(document.text_content(paragraphs[1]), "second");
    }

    #[test]
    fn closes_previous_list_item() {
        let document = parse("<ul><li>one<li>two</ul>");
        let items = document.find_elements("li");
        assert_eq!(items.len(), 2);
        assert_eq!(document.text_content(items[0]), "one");
        assert_eq!(document.text_content(items[1]), "two");
    }

    #[test]
    fn void_elements_do_not_capture_following_content() {
        let document = parse("<p>a<br>b<img src=x>c</p>");
        let paragraph = document.find_elements("p")[0];
        let tags: Vec<&str> = document
            .children(paragraph)
            .iter()
            .filter_map(|id| document.tag_name(*id))
            .collect();
        assert_eq!(tags, vec!["br", "img"]);
        assert_eq!(document.text_content(paragraph), "abc");
    }

    #[test]
    fn keeps_raw_style_text_as_a_child() {
        let document = parse("<style>p { color: #f00; }</style><p>x</p>");
        let style = document.find_elements("style")[0];
        assert_eq!(document.text_content(style), "p { color: #f00; }");
        assert_eq!(body_children(&document), vec!["p"]);
    }

    #[test]
    fn merges_adjacent_text_nodes() {
        let document = parse("<div>a&amp;b</div>");
        let div = document.find_elements("div")[0];
        assert_eq!(document.children(div).len(), 1);
        assert_eq!(document.text_content(div), "a&b");
    }
}
