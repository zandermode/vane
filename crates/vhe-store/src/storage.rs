//! Persistent per-origin key-value storage backed by a tab-separated file.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::origin_directory;

/// A durable key-value area scoped to one origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistentStorage {
    path: PathBuf,
    entries: BTreeMap<String, String>,
}

impl PersistentStorage {
    /// Open (creating when needed) the storage area for `origin` under `root`.
    pub fn open(root: &Path, origin: &str) -> io::Result<Self> {
        let directory = root.join(origin_directory(origin));
        fs::create_dir_all(&directory)?;
        let path = directory.join("storage.tsv");
        let entries = if path.exists() {
            read_entries(&path)?
        } else {
            BTreeMap::new()
        };
        Ok(PersistentStorage { path, entries })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(String::as_str)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn set(&mut self, key: &str, value: &str) -> io::Result<()> {
        self.entries.insert(key.to_owned(), value.to_owned());
        self.flush()
    }

    pub fn remove(&mut self, key: &str) -> io::Result<bool> {
        let removed = self.entries.remove(key).is_some();
        if removed {
            self.flush()?;
        }
        Ok(removed)
    }

    pub fn clear(&mut self) -> io::Result<()> {
        self.entries.clear();
        self.flush()
    }

    /// Rewrite the backing file from the in-memory map.
    pub fn flush(&self) -> io::Result<()> {
        let mut output = String::new();
        for (key, value) in &self.entries {
            output.push_str(&escape(key));
            output.push('\t');
            output.push_str(&escape(value));
            output.push('\n');
        }
        fs::write(&self.path, output)
    }
}

fn read_entries(path: &Path) -> io::Result<BTreeMap<String, String>> {
    let text = fs::read_to_string(path)?;
    let mut entries = BTreeMap::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let Some((key, value)) = line.split_once('\t') else {
            continue;
        };
        let (Some(key), Some(value)) = (unescape(key), unescape(value)) else {
            continue;
        };
        entries.insert(key, value);
    }
    Ok(entries)
}

fn escape(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => output.push_str("\\\\"),
            '\t' => output.push_str("\\t"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            other => output.push(other),
        }
    }
    output
}

fn unescape(value: &str) -> Option<String> {
    let mut output = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            output.push(ch);
            continue;
        }
        match chars.next()? {
            '\\' => output.push('\\'),
            't' => output.push('\t'),
            'n' => output.push('\n'),
            'r' => output.push('\r'),
            _ => return None,
        }
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_root() -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("vhe-store-{}-{id}", std::process::id()))
    }

    #[test]
    fn persists_values_across_reopen() {
        let root = temp_root();
        {
            let mut storage = PersistentStorage::open(&root, "https://example.com").unwrap();
            storage.set("theme", "dark").unwrap();
            storage.set("line", "a\tb\nc").unwrap();
        }
        let storage = PersistentStorage::open(&root, "https://example.com").unwrap();
        assert_eq!(storage.get("theme"), Some("dark"));
        assert_eq!(storage.get("line"), Some("a\tb\nc"));
        assert_eq!(storage.len(), 2);
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn isolates_origins() {
        let root = temp_root();
        let mut first = PersistentStorage::open(&root, "https://a.example").unwrap();
        let mut second = PersistentStorage::open(&root, "https://b.example").unwrap();
        first.set("k", "one").unwrap();
        second.set("k", "two").unwrap();
        assert_eq!(first.get("k"), Some("one"));
        assert_eq!(second.get("k"), Some("two"));
        assert_ne!(first.path(), second.path());
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn removes_and_clears() {
        let root = temp_root();
        let mut storage = PersistentStorage::open(&root, "http://example.com").unwrap();
        storage.set("a", "1").unwrap();
        storage.set("b", "2").unwrap();
        assert!(storage.remove("a").unwrap());
        assert!(!storage.remove("a").unwrap());
        storage.clear().unwrap();
        assert!(storage.is_empty());
        let reopened = PersistentStorage::open(&root, "http://example.com").unwrap();
        assert!(reopened.is_empty());
        fs::remove_dir_all(&root).ok();
    }
}
