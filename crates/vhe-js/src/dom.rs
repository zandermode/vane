//! Minimal DOM bindings connecting the JavaScript engine to the vhe-html arena.
//!
//! Nodes are exposed to scripts as ordinary objects carrying two hidden keys
//! (kind and arena id); `Interpreter` intercepts member access for those
//! objects so `textContent`, `tagName`, `children` and friends behave like
//! accessors. This keeps the value model unchanged while still giving scripts a
//! real, mutable DOM tree instead of a mock.
//!
//! Covered today: `document`, `getElementById`, `createElement`,
//! `createTextNode`, `appendChild`, `removeChild`, `setAttribute`,
//! `getAttribute`, `removeAttribute`, `textContent`, `querySelector` /
//! `querySelectorAll` for tag/id/class selectors with descendant combinators,
//! event listeners (`addEventListener`/`removeEventListener`/`dispatchEvent`/
//! `click`) and animation-frame callbacks.
//!
//! Not covered: `innerHTML`, `classList`, `style`, `insertBefore`/`replaceChild`,
//! `DocumentFragment`, shadow DOM, mutations observers and attribute-name case
//! folding.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use vhe_html::{Document, NodeData, NodeId};

use crate::value::{Object, Value};

/// Hidden property holding the handle kind (`document`/`element`/`text`/`comment`).
pub(crate) const KIND_KEY: &str = "\u{0}vhe.kind";
/// Hidden property holding the arena node id.
pub(crate) const NODE_KEY: &str = "\u{0}vhe.node";
/// Hidden property marking an object as a DOM event.
pub(crate) const EVENT_KEY: &str = "\u{0}vhe.event";

pub(crate) const KIND_DOCUMENT: &str = "document";
pub(crate) const KIND_ELEMENT: &str = "element";
pub(crate) const KIND_TEXT: &str = "text";
pub(crate) const KIND_COMMENT: &str = "comment";

fn handle(kind: &str, node: NodeId) -> Value {
    let object = Object::new();
    {
        let mut object = object.borrow_mut();
        object
            .props
            .insert(KIND_KEY.to_string(), Value::string(kind));
        object
            .props
            .insert(NODE_KEY.to_string(), Value::Number(node as f64));
    }
    Value::Object(object)
}

/// Returns the handle kind and arena id when `value` is a DOM node object.
pub(crate) fn node_handle(value: &Value) -> Option<(String, NodeId)> {
    let Value::Object(object) = value else {
        return None;
    };
    let object = object.borrow();
    let kind = match object.props.get(KIND_KEY) {
        Some(Value::String(kind)) => kind.to_string(),
        _ => return None,
    };
    let node = match object.props.get(NODE_KEY) {
        Some(Value::Number(node)) if *node >= 0.0 => *node as NodeId,
        _ => return None,
    };
    Some((kind, node))
}

/// Builds a handle for `node` based on its current arena data.
pub(crate) fn node_value(document: &Document, node: NodeId) -> Value {
    let kind = match &document.node(node).data {
        NodeData::Document => KIND_DOCUMENT,
        NodeData::Element { .. } => KIND_ELEMENT,
        NodeData::Text { .. } => KIND_TEXT,
        NodeData::Comment { .. } => KIND_COMMENT,
    };
    handle(kind, node)
}

/// True when `value` is an event object created by this binding.
pub(crate) fn is_event_object(value: &Value) -> bool {
    let Value::Object(object) = value else {
        return false;
    };
    matches!(
        object.borrow().props.get(EVENT_KEY),
        Some(Value::Boolean(true))
    )
}

/// Creates a bubbling event object of `type_name`.
pub(crate) fn make_event(type_name: &str) -> Value {
    let event = Object::new();
    {
        let mut event = event.borrow_mut();
        event
            .props
            .insert("type".to_string(), Value::string(type_name));
        event
            .props
            .insert("bubbles".to_string(), Value::Boolean(true));
        event
            .props
            .insert("defaultPrevented".to_string(), Value::Boolean(false));
        event
            .props
            .insert("propagationStopped".to_string(), Value::Boolean(false));
        event
            .props
            .insert(EVENT_KEY.to_string(), Value::Boolean(true));
    }
    Value::Object(event)
}

/// Normalises the argument of `dispatchEvent` into an event object.
pub(crate) fn ensure_event(value: &Value) -> Value {
    let event = match value {
        Value::Object(_) => value.clone(),
        Value::Undefined | Value::Null => make_event(""),
        other => make_event(&other.to_js_string()),
    };
    if object_property(&event, "type").is_none() {
        set_object_property(&event, "type", Value::string(""));
    }
    if object_property(&event, "defaultPrevented").is_none() {
        set_object_property(&event, "defaultPrevented", Value::Boolean(false));
    }
    if object_property(&event, "propagationStopped").is_none() {
        set_object_property(&event, "propagationStopped", Value::Boolean(false));
    }
    set_object_property(&event, EVENT_KEY, Value::Boolean(true));
    event
}

/// Reads a property from an event object (also works for non-events).
pub(crate) fn object_property(value: &Value, key: &str) -> Option<Value> {
    let Value::Object(object) = value else {
        return None;
    };
    object.borrow().props.get(key).cloned()
}

/// Writes a property on an event object.
pub(crate) fn set_object_property(value: &Value, key: &str, property: Value) {
    if let Value::Object(object) = value {
        object.borrow_mut().props.insert(key.to_string(), property);
    }
}

/// Event state flags read defensively as booleans.
pub(crate) fn event_flag(value: &Value, key: &str) -> bool {
    object_property(value, key).is_some_and(|property| property.is_truthy())
}

/// Mutable DOM state owned by the interpreter: the shared arena, listeners,
/// dirty flag and pending animation-frame callbacks.
pub(crate) struct DomState {
    pub document: Rc<RefCell<Document>>,
    listeners: HashMap<(NodeId, String), Vec<Value>>,
    dirty: bool,
    frames: Vec<(f64, Value)>,
    next_frame: f64,
}

impl DomState {
    pub fn new(document: Rc<RefCell<Document>>) -> Self {
        Self {
            document,
            listeners: HashMap::new(),
            dirty: false,
            frames: Vec::new(),
            next_frame: 0.0,
        }
    }

    pub fn document_value(&self) -> Value {
        let root = self.document.borrow().root();
        handle(KIND_DOCUMENT, root)
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    pub fn push_frame(&mut self, callback: Value) -> f64 {
        self.next_frame += 1.0;
        self.frames.push((self.next_frame, callback));
        self.next_frame
    }

    pub fn cancel_frame(&mut self, id: f64) {
        self.frames.retain(|(frame, _)| *frame != id);
    }

    pub fn take_frames(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.frames)
            .into_iter()
            .map(|(_, callback)| callback)
            .collect()
    }

    pub fn add_listener(&mut self, node: NodeId, event: &str, callback: Value) {
        self.listeners
            .entry((node, event.to_string()))
            .or_default()
            .push(callback);
        self.mark_dirty();
    }

    pub fn remove_listener(&mut self, node: NodeId, event: &str, callback: &Value) {
        if let Some(list) = self.listeners.get_mut(&(node, event.to_string())) {
            list.retain(|listener| !listener.strict_equals(callback));
        }
    }

    pub fn listeners_for(&self, node: NodeId, event: &str) -> Vec<Value> {
        self.listeners
            .get(&(node, event.to_string()))
            .cloned()
            .unwrap_or_default()
    }

    pub fn node_value(&self, node: NodeId) -> Value {
        node_value(&self.document.borrow(), node)
    }

    /// Finds an element with `id` that is still reachable from the document
    /// root (detached nodes are not found).
    pub fn element_by_id(&self, id: &str) -> Option<NodeId> {
        let document = self.document.borrow();
        let mut stack = vec![document.root()];
        while let Some(node) = stack.pop() {
            if document.attribute(node, "id") == Some(id) {
                return Some(node);
            }
            stack.extend(document.children(node).iter().copied());
        }
        None
    }

    pub fn create_element(&mut self, tag_name: &str) -> NodeId {
        let node = self.document.borrow_mut().create(NodeData::Element {
            tag_name: tag_name.to_ascii_lowercase(),
            attributes: Vec::new(),
        });
        self.mark_dirty();
        node
    }

    pub fn create_text(&mut self, text: &str) -> NodeId {
        let node = self.document.borrow_mut().create(NodeData::Text {
            data: text.to_string(),
        });
        self.mark_dirty();
        node
    }

    pub fn append_child(&mut self, parent: NodeId, child: NodeId) {
        self.document.borrow_mut().append_child(parent, child);
        self.mark_dirty();
    }

    pub fn remove_child(&mut self, parent: NodeId, child: NodeId) -> bool {
        let detached = {
            let mut document = self.document.borrow_mut();
            if document.parent(child) != Some(parent) {
                false
            } else {
                document
                    .node_mut(parent)
                    .children
                    .retain(|candidate| *candidate != child);
                document.node_mut(child).parent = None;
                document.mark_dirty(parent);
                true
            }
        };
        if detached {
            self.mark_dirty();
        }
        detached
    }

    pub fn is_ancestor(&self, ancestor: NodeId, node: NodeId) -> bool {
        let document = self.document.borrow();
        let mut current = Some(node);
        while let Some(candidate) = current {
            if candidate == ancestor {
                return true;
            }
            current = document.parent(candidate);
        }
        false
    }

    pub fn set_text(&mut self, node: NodeId, text: String) {
        {
            let mut document = self.document.borrow_mut();
            let text_like = matches!(
                document.node(node).data,
                NodeData::Text { .. } | NodeData::Comment { .. }
            );
            if text_like {
                match &mut document.node_mut(node).data {
                    NodeData::Text { data } | NodeData::Comment { data } => *data = text,
                    _ => unreachable!("text-like nodes keep their data variant"),
                }
            } else {
                let children: Vec<NodeId> = document.children(node).to_vec();
                for child in children {
                    document.node_mut(child).parent = None;
                }
                document.node_mut(node).children.clear();
                if !text.is_empty() {
                    let text_node = document.create(NodeData::Text { data: text });
                    document.append_child(node, text_node);
                }
            }
            document.mark_dirty(node);
        }
        self.mark_dirty();
    }

    pub fn set_attribute(&mut self, node: NodeId, name: &str, value: String) {
        self.document.borrow_mut().set_attribute(node, name, value);
        self.mark_dirty();
    }

    pub fn remove_attribute(&mut self, node: NodeId, name: &str) {
        {
            let mut document = self.document.borrow_mut();
            if let NodeData::Element { attributes, .. } = &mut document.node_mut(node).data {
                attributes.retain(|attribute| attribute.name != name);
            }
            document.mark_dirty(node);
        }
        self.mark_dirty();
    }

    /// Reads a computed DOM property for a node handle.
    pub fn property(&self, kind: &str, node: NodeId, key: &str) -> Option<Value> {
        let document = self.document.borrow();
        match kind {
            KIND_DOCUMENT => match key {
                "nodeType" => Some(Value::Number(9.0)),
                "nodeName" => Some(Value::string("#document")),
                "documentElement" => document
                    .find_elements("html")
                    .first()
                    .map(|node| handle(KIND_ELEMENT, *node)),
                "head" => document
                    .find_elements("head")
                    .first()
                    .map(|node| handle(KIND_ELEMENT, *node)),
                "body" => document
                    .find_elements("body")
                    .first()
                    .map(|node| handle(KIND_ELEMENT, *node)),
                "title" => Some(Value::string(document.title().unwrap_or_default())),
                "children" => Some(child_array(&document, node, false)),
                "childNodes" => Some(child_array(&document, node, true)),
                _ => None,
            },
            KIND_ELEMENT => match key {
                "nodeType" => Some(Value::Number(1.0)),
                "nodeName" | "tagName" => document
                    .tag_name(node)
                    .map(|tag| Value::string(tag.to_ascii_uppercase())),
                "localName" => document.tag_name(node).map(Value::string),
                "id" => Some(Value::string(document.attribute(node, "id").unwrap_or(""))),
                "className" => Some(Value::string(
                    document.attribute(node, "class").unwrap_or(""),
                )),
                "textContent" => Some(Value::string(document.text_content(node))),
                "value" => Some(Value::string(
                    document
                        .attribute(node, "value")
                        .map(str::to_string)
                        .unwrap_or_else(|| document.text_content(node)),
                )),
                "parentNode" => document
                    .parent(node)
                    .map(|parent| node_value(&document, parent)),
                "parentElement" => document
                    .parent(node)
                    .filter(|parent| document.tag_name(*parent).is_some())
                    .map(|parent| handle(KIND_ELEMENT, parent)),
                "firstChild" => document
                    .children(node)
                    .first()
                    .map(|child| node_value(&document, *child)),
                "lastChild" => document
                    .children(node)
                    .last()
                    .map(|child| node_value(&document, *child)),
                "children" => Some(child_array(&document, node, false)),
                "childNodes" => Some(child_array(&document, node, true)),
                _ => None,
            },
            KIND_TEXT | KIND_COMMENT => match key {
                "nodeType" => Some(Value::Number(if kind == KIND_TEXT { 3.0 } else { 8.0 })),
                "nodeName" => Some(Value::string(if kind == KIND_TEXT {
                    "#text"
                } else {
                    "#comment"
                })),
                "data" | "nodeValue" | "textContent" => node_data(&document, node),
                "parentNode" => document
                    .parent(node)
                    .map(|parent| node_value(&document, parent)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Writes a mutable DOM property; returns false when `key` is not handled.
    pub fn set_property(&mut self, kind: &str, node: NodeId, key: &str, value: &Value) -> bool {
        match (kind, key) {
            (KIND_DOCUMENT, "title") => {
                self.set_title(&value.to_js_string());
                true
            }
            (KIND_ELEMENT, "textContent") => {
                self.set_text(node, value.to_js_string());
                true
            }
            (KIND_ELEMENT, "id") => {
                self.set_attribute(node, "id", value.to_js_string());
                true
            }
            (KIND_ELEMENT, "className") => {
                self.set_attribute(node, "class", value.to_js_string());
                true
            }
            (KIND_ELEMENT, "value") => {
                self.set_attribute(node, "value", value.to_js_string());
                true
            }
            (KIND_TEXT | KIND_COMMENT, "data" | "nodeValue" | "textContent") => {
                self.set_text(node, value.to_js_string());
                true
            }
            _ => false,
        }
    }

    fn set_title(&mut self, text: &str) {
        {
            let mut document = self.document.borrow_mut();
            let title = document.find_elements("title").first().copied();
            match title {
                Some(title) => {
                    document.node_mut(title).data = NodeData::Text {
                        data: text.to_string(),
                    };
                    document.mark_dirty(title);
                }
                None => {
                    let title = document.create(NodeData::Element {
                        tag_name: "title".to_string(),
                        attributes: Vec::new(),
                    });
                    let text_node = document.create(NodeData::Text {
                        data: text.to_string(),
                    });
                    document.append_child(title, text_node);
                    let parent = document
                        .find_elements("head")
                        .first()
                        .copied()
                        .unwrap_or_else(|| document.root());
                    document.append_child(parent, title);
                }
            }
        }
        self.mark_dirty();
    }

    /// Evaluates a simple selector (tag, `#id`, `.class`, `*`, descendant
    /// combinators and comma groups) below `scope`.
    pub fn select(&self, scope: NodeId, selector: &str) -> Vec<NodeId> {
        let document = self.document.borrow();
        let mut results: Vec<NodeId> = Vec::new();
        for group in selector.split(',') {
            let chain: Vec<&str> = group.split_whitespace().collect();
            if chain.is_empty() {
                continue;
            }
            let mut candidates = Vec::new();
            collect_descendants(&document, scope, &mut candidates);
            for candidate in candidates {
                if !results.contains(&candidate) && matches_chain(&document, candidate, &chain) {
                    results.push(candidate);
                }
            }
        }
        results
    }
}

fn node_data(document: &Document, node: NodeId) -> Option<Value> {
    match &document.node(node).data {
        NodeData::Text { data } | NodeData::Comment { data } => Some(Value::string(data.clone())),
        _ => None,
    }
}

fn child_array(document: &Document, node: NodeId, include_all: bool) -> Value {
    let children: Vec<Value> = if include_all {
        document
            .children(node)
            .iter()
            .map(|child| node_value(document, *child))
            .collect()
    } else {
        document
            .element_children(node)
            .into_iter()
            .map(|child| handle(KIND_ELEMENT, child))
            .collect()
    };
    Value::Array(Rc::new(RefCell::new(children)))
}

fn collect_descendants(document: &Document, node: NodeId, output: &mut Vec<NodeId>) {
    for child in document.children(node) {
        output.push(*child);
        collect_descendants(document, *child, output);
    }
}

fn matches_chain(document: &Document, node: NodeId, chain: &[&str]) -> bool {
    let Some(last) = chain.last() else {
        return false;
    };
    if !matches_simple(document, node, last) {
        return false;
    }
    let mut current = node;
    for part in chain.iter().rev().skip(1) {
        let mut found = None;
        let mut parent = document.parent(current);
        while let Some(candidate) = parent {
            if matches_simple(document, candidate, part) {
                found = Some(candidate);
                break;
            }
            parent = document.parent(candidate);
        }
        match found {
            Some(candidate) => current = candidate,
            None => return false,
        }
    }
    true
}

fn matches_simple(document: &Document, node: NodeId, selector: &str) -> bool {
    let Some(tag) = document.tag_name(node) else {
        return false;
    };
    let tag_len = selector.find(['#', '.']).unwrap_or(selector.len());
    let (tag_part, mut rest) = selector.split_at(tag_len);
    if !tag_part.is_empty() && tag_part != "*" && !tag_part.eq_ignore_ascii_case(tag) {
        return false;
    }
    while !rest.is_empty() {
        let marker = rest.chars().next().unwrap_or_default();
        if marker != '#' && marker != '.' {
            return false;
        }
        rest = &rest[marker.len_utf8()..];
        let end = rest.find(['#', '.']).unwrap_or(rest.len());
        let (name, tail) = rest.split_at(end);
        rest = tail;
        if name.is_empty() {
            return false;
        }
        if marker == '#' {
            if document.attribute(node, "id") != Some(name) {
                return false;
            }
        } else {
            let classes = document.attribute(node, "class").unwrap_or("");
            if !classes.split_whitespace().any(|token| token == name) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interpreter::Interpreter;

    fn setup(source: &str) -> (Interpreter, Rc<RefCell<Document>>) {
        let document = Rc::new(RefCell::new(vhe_html::parse(source)));
        (Interpreter::with_document(document.clone()), document)
    }

    fn eval(interpreter: &mut Interpreter, source: &str) -> String {
        interpreter
            .run(source)
            .unwrap_or_else(|error| panic!("{source} failed: {error}"))
            .to_js_string()
    }

    #[test]
    fn reads_document_queries() {
        let (mut js, _) =
            setup(r#"<html><body><div id="app" class="panel"><span>hi</span></div></body></html>"#);
        assert_eq!(
            eval(&mut js, "document.getElementById('app').textContent"),
            "hi"
        );
        assert_eq!(
            eval(&mut js, "document.querySelector('.panel span').tagName"),
            "SPAN"
        );
        assert_eq!(
            eval(&mut js, "document.querySelector('#app').className"),
            "panel"
        );
        assert_eq!(
            eval(&mut js, "document.querySelectorAll('div').length"),
            "1"
        );
        assert_eq!(
            eval(&mut js, "document.getElementById('missing') === null"),
            "true"
        );
    }

    #[test]
    fn creates_and_mutates_nodes() {
        let (mut js, document) = setup("<body><div id='host'></div></body>");
        eval(
            &mut js,
            "
            const host = document.getElementById('host');
            const paragraph = document.createElement('p');
            paragraph.textContent = 'hello';
            paragraph.setAttribute('class', 'note');
            paragraph.id = 'message';
            host.appendChild(paragraph);
            ",
        );
        assert!(js.take_dirty());
        assert_eq!(
            eval(&mut js, "document.getElementById('message').textContent"),
            "hello"
        );
        assert_eq!(
            eval(&mut js, "document.querySelector('p.note').tagName"),
            "P"
        );
        assert_eq!(eval(&mut js, "host.children.length"), "1");
        assert_eq!(eval(&mut js, "host.firstChild.nodeType"), "1");

        let document = document.borrow();
        let host = document.get_element_by_id("host").expect("host");
        assert_eq!(document.children(host).len(), 1);
    }

    #[test]
    fn removes_attributes_and_nodes() {
        let (mut js, document) = setup("<body><div id='x' data-role='note'></div></body>");
        eval(
            &mut js,
            "
            const element = document.getElementById('x');
            element.removeAttribute('data-role');
            element.remove();
            ",
        );
        assert_eq!(
            eval(&mut js, "document.getElementById('x') === null"),
            "true"
        );
        assert_eq!(
            eval(&mut js, "document.querySelectorAll('div').length"),
            "0"
        );
        let document = document.borrow();
        let body = document.find_elements("body")[0];
        assert!(document.children(body).is_empty());
    }

    #[test]
    fn dispatches_click_and_custom_events() {
        let (mut js, _) = setup("<body><div id='btn'><span id='label'>0</span></div></body>");
        eval(
            &mut js,
            "
            let clicks = 0;
            const button = document.getElementById('btn');
            const label = document.getElementById('label');
            button.addEventListener('click', function (event) {
                clicks += 1;
                label.textContent = 'clicks:' + clicks;
                event.preventDefault();
            });
            button.click();
            button.click();
            ",
        );
        assert_eq!(
            eval(&mut js, "document.getElementById('label').textContent"),
            "clicks:2"
        );
        assert_eq!(
            eval(
                &mut js,
                "document.getElementById('btn').dispatchEvent({ type: 'click' })"
            ),
            "false"
        );
        assert_eq!(eval(&mut js, "clicks"), "3");
    }

    #[test]
    fn events_bubble_and_can_be_unbound() {
        let (mut js, _) = setup("<body><div id='outer'><div id='inner'></div></div></body>");
        eval(
            &mut js,
            "
            let order = '';
            document.getElementById('outer').addEventListener('click', function () {
                order += 'outer';
            });
            document.getElementById('inner').addEventListener('click', function () {
                order += 'inner:';
            });
            document.getElementById('inner').click();
            ",
        );
        assert_eq!(eval(&mut js, "order"), "inner:outer");

        eval(
            &mut js,
            "
            let count = 0;
            function handler() { count += 1; }
            const target = document.getElementById('inner');
            target.addEventListener('click', handler);
            target.click();
            target.removeEventListener('click', handler);
            target.click();
            ",
        );
        assert_eq!(eval(&mut js, "count"), "1");
    }

    #[test]
    fn animation_frames_run_once() {
        let (mut js, _) = setup("<body><p id='p'>idle</p></body>");
        let source = "
            let frames = [];
            requestAnimationFrame(function (time) {
                frames.push(time);
                document.getElementById('p').textContent = 'frame:' + time;
            });
        ";
        js.run(source).unwrap();
        assert_eq!(js.flush_animation_frames().unwrap(), 1);
        assert_eq!(
            eval(&mut js, "document.getElementById('p').textContent"),
            "frame:0"
        );
        assert_eq!(eval(&mut js, "frames.length"), "1");
        assert_eq!(js.flush_animation_frames().unwrap(), 0);
    }
}
