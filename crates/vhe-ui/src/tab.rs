//! Tab model: open tabs, the active tab and per-tab navigation history.

use crate::history::History;

/// A single browser tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub id: u64,
    pub title: String,
    pub url: String,
    pub loading: bool,
    pub history: History,
}

impl Tab {
    fn new(id: u64) -> Self {
        Tab {
            id,
            title: String::new(),
            url: String::new(),
            loading: false,
            history: History::new(),
        }
    }
}

/// An ordered set of tabs with exactly one active tab once non-empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabStrip {
    tabs: Vec<Tab>,
    active: Option<u64>,
    next_id: u64,
}

impl TabStrip {
    pub fn new() -> Self {
        TabStrip::default()
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_id(&self) -> Option<u64> {
        self.active
    }

    pub fn active(&self) -> Option<&Tab> {
        self.active.and_then(|id| self.get(id))
    }

    pub fn active_mut(&mut self) -> Option<&mut Tab> {
        let id = self.active?;
        self.get_mut(id)
    }

    pub fn get(&self, id: u64) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    /// Open a new tab and make it active.
    pub fn open(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab::new(id));
        self.active = Some(id);
        id
    }

    /// Close a tab. When the active tab is closed the neighbouring tab (next,
    /// otherwise previous) becomes active.
    pub fn close(&mut self, id: u64) -> Option<Tab> {
        let index = self.tabs.iter().position(|tab| tab.id == id)?;
        let removed = self.tabs.remove(index);
        if self.active == Some(id) {
            self.active = self
                .tabs
                .get(index)
                .or_else(|| {
                    index
                        .checked_sub(1)
                        .and_then(|previous| self.tabs.get(previous))
                })
                .map(|tab| tab.id);
        }
        Some(removed)
    }

    /// Activate a tab; returns false when the id is unknown.
    pub fn activate(&mut self, id: u64) -> bool {
        if self.get(id).is_some() {
            self.active = Some(id);
            true
        } else {
            false
        }
    }

    /// Move the active selection by `delta` positions, clamped to the strip.
    pub fn cycle(&mut self, delta: isize) {
        if self.tabs.is_empty() {
            return;
        }
        let current = self
            .tabs
            .iter()
            .position(|tab| Some(tab.id) == self.active)
            .unwrap_or(0) as isize;
        let target = (current + delta).clamp(0, self.tabs.len() as isize - 1);
        self.active = Some(self.tabs[target as usize].id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_and_activates_tabs() {
        let mut strip = TabStrip::new();
        let first = strip.open();
        let second = strip.open();
        assert_eq!(strip.len(), 2);
        assert_eq!(strip.active_id(), Some(second));
        assert!(strip.activate(first));
        assert_eq!(strip.active().unwrap().id, first);
        assert!(!strip.activate(999));
    }

    #[test]
    fn closing_active_tab_selects_a_neighbour() {
        let mut strip = TabStrip::new();
        let first = strip.open();
        let second = strip.open();
        let third = strip.open();
        assert_eq!(strip.close(third).unwrap().id, third);
        assert_eq!(strip.active_id(), Some(second));
        assert_eq!(strip.close(second).unwrap().id, second);
        assert_eq!(strip.active_id(), Some(first));
        assert_eq!(strip.close(first).unwrap().id, first);
        assert_eq!(strip.active_id(), None);
        assert!(strip.is_empty());
    }

    #[test]
    fn closing_inactive_tab_keeps_selection() {
        let mut strip = TabStrip::new();
        let first = strip.open();
        let second = strip.open();
        assert!(strip.close(first).is_some());
        assert_eq!(strip.active_id(), Some(second));
    }

    #[test]
    fn cycling_clamps_to_bounds() {
        let mut strip = TabStrip::new();
        let first = strip.open();
        let second = strip.open();
        strip.cycle(-5);
        assert_eq!(strip.active_id(), Some(first));
        strip.cycle(5);
        assert_eq!(strip.active_id(), Some(second));
    }
}
