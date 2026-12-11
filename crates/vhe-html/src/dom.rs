//! Arena-backed DOM tree produced by the Phase 1 tree builder.

pub type NodeId = usize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeData {
    Document,
    Element {
        tag_name: String,
        attributes: Vec<Attribute>,
    },
    Text {
        data: String,
    },
    Comment {
        data: String,
    },
}

pub struct Node {
    pub data: NodeData,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
}

pub struct Document {
    nodes: Vec<Node>,
    doctype: Option<String>,
    /// Nodes whose subtree changed since the last [`Document::take_dirty`].
    /// Used by the retained render session to drive incremental restyle and
    /// layout. Mutating helpers append here; direct `node_mut` writes must call
    /// [`Document::mark_dirty`] explicitly.
    dirty: Vec<NodeId>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    pub fn new() -> Self {
        Self {
            nodes: vec![Node {
                data: NodeData::Document,
                parent: None,
                children: Vec::new(),
            }],
            doctype: None,
            dirty: Vec::new(),
        }
    }

    /// Records that `id` (and therefore its subtree) changed.
    pub fn mark_dirty(&mut self, id: NodeId) {
        if !self.dirty.contains(&id) {
            self.dirty.push(id);
        }
    }

    /// Nodes marked dirty since the last [`Document::take_dirty`].
    pub fn dirty_nodes(&self) -> &[NodeId] {
        &self.dirty
    }

    /// Consumes and returns the current dirty node list.
    pub fn take_dirty(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.dirty)
    }

    pub fn create(&mut self, data: NodeData) -> NodeId {
        let id = self.nodes.len();
        self.nodes.push(Node {
            data,
            parent: None,
            children: Vec::new(),
        });
        id
    }

    pub fn append_child(&mut self, parent: NodeId, child: NodeId) {
        if let Some(existing) = self.nodes[child].parent {
            self.nodes[existing]
                .children
                .retain(|candidate| *candidate != child);
        }
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.push(child);
        self.mark_dirty(child);
    }

    pub fn root(&self) -> NodeId {
        0
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id]
    }

    pub fn node_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.nodes[id]
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id].parent
    }

    pub fn children(&self, id: NodeId) -> &[NodeId] {
        &self.nodes[id].children
    }

    pub fn tag_name(&self, id: NodeId) -> Option<&str> {
        match &self.nodes[id].data {
            NodeData::Element { tag_name, .. } => Some(tag_name),
            _ => None,
        }
    }

    pub fn attributes(&self, id: NodeId) -> &[Attribute] {
        match &self.nodes[id].data {
            NodeData::Element { attributes, .. } => attributes,
            _ => &[],
        }
    }

    pub fn attribute(&self, id: NodeId, name: &str) -> Option<&str> {
        self.attributes(id)
            .iter()
            .find(|attribute| attribute.name == name)
            .map(|attribute| attribute.value.as_str())
    }

    pub fn set_attribute(&mut self, id: NodeId, name: &str, value: String) {
        if let NodeData::Element { attributes, .. } = &mut self.nodes[id].data {
            if let Some(attribute) = attributes
                .iter_mut()
                .find(|attribute| attribute.name == name)
            {
                attribute.value = value;
            } else {
                attributes.push(Attribute {
                    name: name.to_owned(),
                    value,
                });
            }
        }
        self.mark_dirty(id);
    }

    pub fn element_children(&self, id: NodeId) -> Vec<NodeId> {
        self.nodes[id]
            .children
            .iter()
            .copied()
            .filter(|child| matches!(self.nodes[*child].data, NodeData::Element { .. }))
            .collect()
    }

    pub fn text_content(&self, id: NodeId) -> String {
        let mut output = String::new();
        self.collect_text(id, &mut output);
        output
    }

    fn collect_text(&self, id: NodeId, output: &mut String) {
        match &self.nodes[id].data {
            NodeData::Text { data } => output.push_str(data),
            _ => {
                for child in &self.nodes[id].children {
                    self.collect_text(*child, output);
                }
            }
        }
    }

    pub fn get_element_by_id(&self, id: &str) -> Option<NodeId> {
        self.find(|node| {
            matches!(&node.data, NodeData::Element { attributes, .. }
                if attributes.iter().any(|attribute| attribute.name == "id" && attribute.value == id))
        })
    }

    pub fn find_elements(&self, tag_name: &str) -> Vec<NodeId> {
        let mut found = Vec::new();
        for (id, node) in self.nodes.iter().enumerate() {
            if matches!(&node.data, NodeData::Element { tag_name: name, .. } if name == tag_name) {
                found.push(id);
            }
        }
        found
    }

    pub fn find(&self, predicate: impl Fn(&Node) -> bool) -> Option<NodeId> {
        self.nodes.iter().position(predicate)
    }

    pub fn doctype(&self) -> Option<&str> {
        self.doctype.as_deref()
    }

    pub fn set_doctype(&mut self, name: String) {
        self.doctype = Some(name);
    }

    pub fn title(&self) -> Option<String> {
        let title = self.find_elements("title").into_iter().next()?;
        Some(self.text_content(title))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appending_reparents_and_merges_nothing() {
        let mut document = Document::new();
        let root = document.root();
        let first = document.create(NodeData::Element {
            tag_name: "div".to_owned(),
            attributes: Vec::new(),
        });
        let second = document.create(NodeData::Element {
            tag_name: "span".to_owned(),
            attributes: Vec::new(),
        });
        document.append_child(root, first);
        document.append_child(first, second);
        document.append_child(root, second);
        assert_eq!(document.children(root), &[first, second]);
        assert!(document.children(first).is_empty());
        assert_eq!(document.parent(second), Some(root));
    }

    #[test]
    fn reads_text_content_and_attributes() {
        let mut document = Document::new();
        let root = document.root();
        let element = document.create(NodeData::Element {
            tag_name: "p".to_owned(),
            attributes: vec![Attribute {
                name: "id".to_owned(),
                value: "intro".to_owned(),
            }],
        });
        let text = document.create(NodeData::Text {
            data: "hello".to_owned(),
        });
        document.append_child(root, element);
        document.append_child(element, text);
        assert_eq!(document.text_content(element), "hello");
        assert_eq!(document.get_element_by_id("intro"), Some(element));
        assert_eq!(document.attribute(element, "id"), Some("intro"));
    }
}
