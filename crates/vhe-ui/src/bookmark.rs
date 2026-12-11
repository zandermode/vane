//! Bookmarks with tab-separated file persistence.

use std::fs;
use std::io;
use std::path::Path;

use crate::{escape_field, unescape_field};

/// A saved location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
    pub added_at: u64,
}

/// An ordered bookmark collection keyed by URL.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bookmarks {
    items: Vec<Bookmark>,
}

impl Bookmarks {
    pub fn new() -> Self {
        Bookmarks::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn items(&self) -> &[Bookmark] {
        &self.items
    }

    pub fn contains(&self, url: &str) -> bool {
        self.items.iter().any(|item| item.url == url)
    }

    pub fn get(&self, url: &str) -> Option<&Bookmark> {
        self.items.iter().find(|item| item.url == url)
    }

    /// Add a bookmark, replacing the title when the URL already exists.
    pub fn add(&mut self, title: impl Into<String>, url: impl Into<String>, now: u64) -> bool {
        let url = url.into();
        if let Some(existing) = self.items.iter_mut().find(|item| item.url == url) {
            existing.title = title.into();
            return false;
        }
        self.items.push(Bookmark {
            title: title.into(),
            url,
            added_at: now,
        });
        true
    }

    pub fn remove(&mut self, url: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.url != url);
        before != self.items.len()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut output = String::new();
        for item in &self.items {
            output.push_str(&escape_field(&item.title));
            output.push('\t');
            output.push_str(&escape_field(&item.url));
            output.push('\t');
            output.push_str(&item.added_at.to_string());
            output.push('\n');
        }
        fs::write(path, output)
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let text = fs::read_to_string(path)?;
        let mut bookmarks = Bookmarks::new();
        for line in text.lines().filter(|line| !line.is_empty()) {
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() != 3 {
                continue;
            }
            let (Some(title), Some(url)) = (unescape_field(fields[0]), unescape_field(fields[1]))
            else {
                continue;
            };
            let added_at = fields[2].parse::<u64>().unwrap_or(0);
            bookmarks.add(title, url, added_at);
        }
        Ok(bookmarks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_replaces_by_url_and_removes() {
        let mut bookmarks = Bookmarks::new();
        assert!(bookmarks.add("Example", "http://example.com", 1));
        assert!(!bookmarks.add("Example 2", "http://example.com", 2));
        assert_eq!(bookmarks.len(), 1);
        assert_eq!(
            bookmarks.get("http://example.com").unwrap().title,
            "Example 2"
        );
        assert!(bookmarks.remove("http://example.com"));
        assert!(!bookmarks.remove("http://example.com"));
    }

    #[test]
    fn persists_to_disk() {
        let mut bookmarks = Bookmarks::new();
        bookmarks.add("Tab\there", "http://example.com/a?x=1", 7);
        bookmarks.add("Other", "http://other.test", 8);

        let path = std::env::temp_dir().join(format!(
            "vhe-ui-bookmarks-{}-{}.tsv",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        bookmarks.save(&path).unwrap();
        let loaded = Bookmarks::load(&path).unwrap();
        std::fs::remove_file(&path).ok();

        assert_eq!(loaded, bookmarks);
        assert_eq!(loaded.items()[0].title, "Tab\there");
    }
}
