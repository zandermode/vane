//! Download tracking model. File transfer itself is performed by the host.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadState {
    InProgress,
    Completed,
    Failed(String),
}

impl DownloadState {
    pub fn is_active(&self) -> bool {
        matches!(self, DownloadState::InProgress)
    }
}

/// A single download record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Download {
    pub id: u64,
    pub url: String,
    pub path: String,
    pub received: u64,
    pub total: Option<u64>,
    pub state: DownloadState,
}

impl Download {
    /// Fraction complete in `0.0..=1.0` when the total size is known.
    pub fn progress(&self) -> Option<f64> {
        let total = self.total?;
        if total == 0 {
            return Some(1.0);
        }
        Some((self.received as f64 / total as f64).min(1.0))
    }
}

/// Tracks downloads started by the browser UI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DownloadManager {
    items: Vec<Download>,
    next_id: u64,
}

impl DownloadManager {
    pub fn new() -> Self {
        DownloadManager::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn items(&self) -> &[Download] {
        &self.items
    }

    pub fn get(&self, id: u64) -> Option<&Download> {
        self.items.iter().find(|item| item.id == id)
    }

    pub fn active_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.state.is_active())
            .count()
    }

    /// Register a new download and return its id.
    pub fn start(
        &mut self,
        url: impl Into<String>,
        path: impl Into<String>,
        total: Option<u64>,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.items.push(Download {
            id,
            url: url.into(),
            path: path.into(),
            received: 0,
            total,
            state: DownloadState::InProgress,
        });
        id
    }

    /// Add received bytes; completes automatically when `total` is reached.
    pub fn progress(&mut self, id: u64, bytes: u64) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        if !item.state.is_active() {
            return false;
        }
        item.received = item.received.saturating_add(bytes);
        if matches!(item.total, Some(total) if item.received >= total) {
            item.received = item.total.unwrap_or(item.received);
            item.state = DownloadState::Completed;
        }
        true
    }

    pub fn complete(&mut self, id: u64) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        if let Some(total) = item.total {
            item.received = total;
        }
        item.state = DownloadState::Completed;
        true
    }

    pub fn fail(&mut self, id: u64, message: impl Into<String>) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        item.state = DownloadState::Failed(message.into());
        true
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.id != id);
        before != self.items.len()
    }

    pub fn clear_completed(&mut self) {
        self.items.retain(|item| {
            item.state.is_active() || matches!(item.state, DownloadState::Failed(_))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_progress_until_completion() {
        let mut downloads = DownloadManager::new();
        let id = downloads.start("http://example.com/a.bin", "a.bin", Some(10));
        assert_eq!(downloads.active_count(), 1);
        assert!(downloads.progress(id, 4));
        assert_eq!(downloads.get(id).unwrap().progress(), Some(0.4));
        assert!(downloads.progress(id, 20));
        assert_eq!(downloads.get(id).unwrap().state, DownloadState::Completed);
        assert_eq!(downloads.get(id).unwrap().received, 10);
        assert_eq!(downloads.active_count(), 0);
        assert!(!downloads.progress(id, 1));
    }

    #[test]
    fn records_failures_and_removes() {
        let mut downloads = DownloadManager::new();
        let id = downloads.start("http://example.com/x", "x", None);
        assert!(downloads.fail(id, "connection reset"));
        assert_eq!(
            downloads.get(id).unwrap().state,
            DownloadState::Failed("connection reset".to_owned())
        );
        assert!(downloads.remove(id));
        assert!(!downloads.remove(id));
    }
}
