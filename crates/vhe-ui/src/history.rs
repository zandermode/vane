//! Per-tab navigation history with back/forward semantics.

/// A single visited location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub visited_at: u64,
}

/// A linear history where navigating after going back truncates the forward
/// entries, matching browser behaviour.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    entries: Vec<HistoryEntry>,
    /// Index of the current entry. Only meaningful when `entries` is non-empty.
    index: usize,
}

impl History {
    pub fn new() -> Self {
        History::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    pub fn current(&self) -> Option<&HistoryEntry> {
        self.entries.get(self.index)
    }

    pub fn current_index(&self) -> Option<usize> {
        if self.entries.is_empty() {
            None
        } else {
            Some(self.index)
        }
    }

    pub fn can_back(&self) -> bool {
        !self.entries.is_empty() && self.index > 0
    }

    pub fn can_forward(&self) -> bool {
        !self.entries.is_empty() && self.index + 1 < self.entries.len()
    }

    /// Record a navigation, dropping any forward entries.
    pub fn navigate(&mut self, url: impl Into<String>, title: impl Into<String>, now: u64) {
        let entry = HistoryEntry {
            url: url.into(),
            title: title.into(),
            visited_at: now,
        };
        if self.entries.is_empty() {
            self.entries.push(entry);
            self.index = 0;
            return;
        }
        if self.entries[self.index].url == entry.url {
            // Re-visiting the current location replaces it instead of growing
            // the list, which keeps reloads out of the back stack.
            self.entries[self.index] = entry;
            return;
        }
        self.entries.truncate(self.index + 1);
        self.entries.push(entry);
        self.index = self.entries.len() - 1;
    }

    /// Move back and return the entry now current.
    pub fn back(&mut self) -> Option<&HistoryEntry> {
        if !self.can_back() {
            return None;
        }
        self.index -= 1;
        self.current()
    }

    /// Move forward and return the entry now current.
    pub fn forward(&mut self) -> Option<&HistoryEntry> {
        if !self.can_forward() {
            return None;
        }
        self.index += 1;
        self.current()
    }

    /// Update the title of the current entry.
    pub fn set_current_title(&mut self, title: impl Into<String>) -> bool {
        match self.entries.get_mut(self.index) {
            Some(entry) => {
                entry.title = title.into();
                true
            }
            None => false,
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.index = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_grows_and_back_forward_moves() {
        let mut history = History::new();
        assert!(history.current().is_none());
        history.navigate("http://a", "A", 1);
        history.navigate("http://b", "B", 2);
        history.navigate("http://c", "C", 3);
        assert_eq!(history.len(), 3);
        assert!(history.can_back());
        assert!(!history.can_forward());
        assert_eq!(history.back().unwrap().url, "http://b");
        assert!(history.can_forward());
        assert_eq!(history.forward().unwrap().url, "http://c");
        assert!(history.forward().is_none());
    }

    #[test]
    fn navigating_after_back_truncates_forward_entries() {
        let mut history = History::new();
        history.navigate("http://a", "A", 1);
        history.navigate("http://b", "B", 2);
        history.navigate("http://c", "C", 3);
        history.back();
        history.back();
        history.navigate("http://d", "D", 4);
        assert_eq!(history.len(), 2);
        assert_eq!(history.current().unwrap().url, "http://d");
        assert!(!history.can_forward());
    }

    #[test]
    fn revisiting_current_url_replaces_the_entry() {
        let mut history = History::new();
        history.navigate("http://a", "A", 1);
        history.navigate("http://a", "A2", 2);
        assert_eq!(history.len(), 1);
        assert_eq!(history.current().unwrap().title, "A2");
    }
}
