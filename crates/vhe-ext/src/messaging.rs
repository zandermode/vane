//! Message bus backing `chrome.runtime.sendMessage` / `onMessage` and
//! `chrome.runtime.connect` ports.
//!
//! Vantheor has no event loop: `sendMessage` and port calls only queue here,
//! and [`crate::runtime::ExtensionHost::pump_messages`] delivers queued entries
//! by evaluating them in each recipient's service-worker engine through the
//! `__vheDispatch*` globals installed by the chrome shim.

use std::mem;

use crate::json::Value;

/// One queued `runtime.sendMessage` call.
#[derive(Clone, Debug, PartialEq)]
pub struct QueuedMessage {
    pub sender_id: String,
    /// `Some(extension_id)` for a directed message, `None` to broadcast.
    pub target: Option<String>,
    pub message: Value,
    /// Correlation id used to resolve the sender's callback or promise.
    pub request_id: Option<String>,
}

/// One end-to-end port connection between two extension engines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortLink {
    pub a_id: String,
    pub a_port: String,
    /// `None` when the connection was created without an explicit target and
    /// therefore broadcasts to every loaded extension.
    pub b_id: Option<String>,
    pub b_port: String,
    pub name: String,
}

/// Pending port lifecycle event delivered by the next pump.
#[derive(Clone, Debug, PartialEq)]
pub enum QueuedPortEvent {
    Connect {
        sender_id: String,
        target: Option<String>,
        port_id: String,
        name: String,
    },
    Message {
        target: Option<String>,
        port_id: String,
        message: Value,
    },
    Disconnect {
        target: Option<String>,
        port_id: String,
    },
}

/// FIFO queue shared by every extension engine owned by one host.
#[derive(Debug, Default)]
pub struct MessageBus {
    queue: Vec<QueuedMessage>,
    ports: Vec<PortLink>,
    port_events: Vec<QueuedPortEvent>,
    next_port: u64,
}

impl MessageBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, sender_id: String, target: Option<String>, message: Value) {
        self.push_with_request(sender_id, target, message, None);
    }

    pub fn push_with_request(
        &mut self,
        sender_id: String,
        target: Option<String>,
        message: Value,
        request_id: Option<String>,
    ) {
        self.queue.push(QueuedMessage {
            sender_id,
            target,
            message,
            request_id,
        });
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Removes and returns every queued message.
    pub fn drain(&mut self) -> Vec<QueuedMessage> {
        mem::take(&mut self.queue)
    }

    /// Creates a port connection and returns the peer port id handed to the
    /// receiving engine.
    pub fn connect(
        &mut self,
        sender_id: &str,
        local_port: &str,
        name: &str,
        target: Option<String>,
    ) -> String {
        self.next_port += 1;
        let peer_port = format!("vhe-peer-{}", self.next_port);
        self.ports.push(PortLink {
            a_id: sender_id.to_owned(),
            a_port: local_port.to_owned(),
            b_id: target.clone(),
            b_port: peer_port.clone(),
            name: name.to_owned(),
        });
        self.port_events.push(QueuedPortEvent::Connect {
            sender_id: sender_id.to_owned(),
            target,
            port_id: peer_port.clone(),
            name: name.to_owned(),
        });
        peer_port
    }

    /// Queues `message` from one end of a port connection. Returns `false`
    /// when the port id is unknown (already disconnected).
    pub fn post(&mut self, sender_id: &str, local_port: &str, message: Value) -> bool {
        let Some(index) = self.ports.iter().position(|link| {
            (link.a_id == sender_id && link.a_port == local_port)
                || (link.b_id.as_deref() == Some(sender_id) && link.b_port == local_port)
        }) else {
            return false;
        };
        let link = &self.ports[index];
        let (target, port_id) = if link.a_id == sender_id && link.a_port == local_port {
            (link.b_id.clone(), link.b_port.clone())
        } else {
            (Some(link.a_id.clone()), link.a_port.clone())
        };
        self.port_events.push(QueuedPortEvent::Message {
            target,
            port_id,
            message,
        });
        true
    }

    /// Closes the connection and notifies the other end. Returns `false` when
    /// the port id is unknown.
    pub fn disconnect(&mut self, sender_id: &str, local_port: &str) -> bool {
        let Some(index) = self.ports.iter().position(|link| {
            (link.a_id == sender_id && link.a_port == local_port)
                || (link.b_id.as_deref() == Some(sender_id) && link.b_port == local_port)
        }) else {
            return false;
        };
        let link = self.ports.remove(index);
        let (target, port_id) = if link.a_id == sender_id && link.a_port == local_port {
            (link.b_id, link.b_port)
        } else {
            (Some(link.a_id), link.a_port)
        };
        self.port_events
            .push(QueuedPortEvent::Disconnect { target, port_id });
        true
    }

    /// Number of live port connections.
    pub fn port_count(&self) -> usize {
        self.ports.len()
    }

    /// Number of port events waiting for delivery.
    pub fn pending_port_events(&self) -> usize {
        self.port_events.len()
    }

    /// Removes and returns every queued port event.
    pub fn drain_port_events(&mut self) -> Vec<QueuedPortEvent> {
        mem::take(&mut self.port_events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drains_in_fifo_order() {
        let mut bus = MessageBus::new();
        assert!(bus.is_empty());
        bus.push("a".to_owned(), None, Value::String("one".to_owned()));
        bus.push(
            "b".to_owned(),
            Some("a".to_owned()),
            Value::String("two".to_owned()),
        );
        assert_eq!(bus.len(), 2);
        let drained = bus.drain();
        assert_eq!(drained.len(), 2);
        assert_eq!(drained[0].sender_id, "a");
        assert_eq!(drained[1].target.as_deref(), Some("a"));
        assert!(bus.is_empty());
    }

    #[test]
    fn connects_posts_and_disconnects_ports() {
        let mut bus = MessageBus::new();
        let peer = bus.connect("alice", "vhe-port-1", "sync", Some("bob".to_owned()));
        assert_eq!(peer, "vhe-peer-1");
        assert_eq!(bus.port_count(), 1);

        let events = bus.drain_port_events();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            QueuedPortEvent::Connect { sender_id, target, port_id, name }
                if sender_id == "alice" && target.as_deref() == Some("bob")
                    && port_id == "vhe-peer-1" && name == "sync"
        ));

        assert!(bus.post("alice", "vhe-port-1", Value::Number(1.0)));
        let events = bus.drain_port_events();
        assert!(matches!(
            &events[0],
            QueuedPortEvent::Message { target, port_id, .. }
                if target.as_deref() == Some("bob") && port_id == "vhe-peer-1"
        ));

        // Replies travel in the opposite direction using the peer id.
        assert!(bus.post("bob", "vhe-peer-1", Value::Number(2.0)));
        let events = bus.drain_port_events();
        assert!(matches!(
            &events[0],
            QueuedPortEvent::Message { target, port_id, .. }
                if target.as_deref() == Some("alice") && port_id == "vhe-port-1"
        ));

        assert!(bus.disconnect("bob", "vhe-peer-1"));
        assert_eq!(bus.port_count(), 0);
        let events = bus.drain_port_events();
        assert!(matches!(
            &events[0],
            QueuedPortEvent::Disconnect { target, port_id }
                if target.as_deref() == Some("alice") && port_id == "vhe-port-1"
        ));
        assert!(!bus.post("alice", "vhe-port-1", Value::Null));
    }

    #[test]
    fn broadcast_links_keep_the_peer_endpoint() {
        let mut bus = MessageBus::new();
        bus.connect("alice", "vhe-port-1", "", None);
        let events = bus.drain_port_events();
        assert!(matches!(
            &events[0],
            QueuedPortEvent::Connect { target: None, .. }
        ));
        assert!(bus.post("alice", "vhe-port-1", Value::Null));
        let events = bus.drain_port_events();
        assert!(matches!(
            &events[0],
            QueuedPortEvent::Message { target: None, port_id, .. } if port_id == "vhe-peer-1"
        ));
    }
}
