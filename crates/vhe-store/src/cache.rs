//! HTTP cache with Cache-Control, ETag and Last-Modified handling.
//!
//! Entries are stored as a metadata file plus a raw body file per URL, so the
//! cache survives process restarts without a serialization dependency.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::hash64;

/// A cached response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEntry {
    pub url: String,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub stored_at: u64,
    pub max_age: Option<u64>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

impl CacheEntry {
    /// Build a cache entry from a response. Returns `None` for responses that
    /// must not be stored (`no-store`, unsupported status).
    pub fn from_response(
        url: &str,
        status: u16,
        headers: &[(String, String)],
        body: &[u8],
        now: u64,
    ) -> Option<CacheEntry> {
        if !is_cacheable_status(status) {
            return None;
        }
        let cache_control = header_value(headers, "cache-control").unwrap_or("");
        if has_directive(cache_control, "no-store") {
            return None;
        }
        let max_age = if has_directive(cache_control, "no-cache") {
            Some(0)
        } else {
            directive_value(cache_control, "max-age").and_then(|value| value.parse::<u64>().ok())
        };
        Some(CacheEntry {
            url: url.to_owned(),
            status,
            headers: headers.to_vec(),
            body: body.to_vec(),
            stored_at: now,
            max_age,
            etag: header_value(headers, "etag").map(str::to_owned),
            last_modified: header_value(headers, "last-modified").map(str::to_owned),
        })
    }

    pub fn is_fresh(&self, now: u64) -> bool {
        match self.max_age {
            Some(max_age) => now < self.stored_at.saturating_add(max_age),
            None => false,
        }
    }

    /// Conditional request headers for revalidation, empty when no validator
    /// is available.
    pub fn validators(&self) -> Vec<(String, String)> {
        let mut validators = Vec::new();
        if let Some(etag) = &self.etag {
            validators.push(("If-None-Match".to_owned(), etag.clone()));
        }
        if let Some(last_modified) = &self.last_modified {
            validators.push(("If-Modified-Since".to_owned(), last_modified.clone()));
        }
        validators
    }

    /// Apply a `304 Not Modified` response: refresh age and merge headers.
    pub fn revalidated(&mut self, headers: &[(String, String)], now: u64) {
        self.stored_at = now;
        for (name, value) in headers {
            if let Some(entry) = self
                .headers
                .iter_mut()
                .find(|(existing, _)| existing.eq_ignore_ascii_case(name))
            {
                entry.1 = value.clone();
            } else {
                self.headers.push((name.clone(), value.clone()));
            }
        }
        if let Some(max_age) = directive_value(
            header_value(&self.headers, "cache-control").unwrap_or(""),
            "max-age",
        )
        .and_then(|value| value.parse::<u64>().ok())
        {
            self.max_age = Some(max_age);
        }
    }
}

/// An in-memory collection of cache entries keyed by URL.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpCache {
    entries: Vec<CacheEntry>,
}

impl HttpCache {
    pub fn new() -> Self {
        HttpCache::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[CacheEntry] {
        &self.entries
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn get(&self, url: &str) -> Option<&CacheEntry> {
        self.entries.iter().find(|entry| entry.url == url)
    }

    pub fn get_mut(&mut self, url: &str) -> Option<&mut CacheEntry> {
        self.entries.iter_mut().find(|entry| entry.url == url)
    }

    pub fn store(&mut self, entry: CacheEntry) {
        self.entries.retain(|existing| existing.url != entry.url);
        self.entries.push(entry);
    }

    pub fn remove(&mut self, url: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.url != url);
        self.entries.len() != before
    }

    pub fn remove_expired(&mut self, now: u64) {
        self.entries.retain(|entry| {
            entry.is_fresh(now) || entry.etag.is_some() || entry.last_modified.is_some()
        });
    }

    /// Persist every entry under `directory`.
    pub fn save(&self, directory: &Path) -> io::Result<()> {
        fs::create_dir_all(directory)?;
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if matches!(
                path.extension().and_then(|extension| extension.to_str()),
                Some("meta" | "body")
            ) {
                let _ = fs::remove_file(path);
            }
        }
        for entry in &self.entries {
            let base = directory.join(format!("{:016x}", hash64(entry.url.as_bytes())));
            let meta_path = base.with_extension("meta");
            let body_path = base.with_extension("body");
            let mut meta = String::new();
            meta.push_str("VHE-CACHE-1\n");
            meta.push_str(&escape(&entry.url));
            meta.push('\n');
            meta.push_str(&entry.status.to_string());
            meta.push('\n');
            meta.push_str(&entry.stored_at.to_string());
            meta.push('\n');
            meta.push_str(
                &entry
                    .max_age
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "-".to_owned()),
            );
            meta.push('\n');
            meta.push_str(
                &entry
                    .etag
                    .as_deref()
                    .map(escape)
                    .unwrap_or_else(|| "-".to_owned()),
            );
            meta.push('\n');
            meta.push_str(
                &entry
                    .last_modified
                    .as_deref()
                    .map(escape)
                    .unwrap_or_else(|| "-".to_owned()),
            );
            meta.push('\n');
            meta.push_str(&entry.headers.len().to_string());
            meta.push('\n');
            for (name, value) in &entry.headers {
                meta.push_str(&escape(name));
                meta.push('\t');
                meta.push_str(&escape(value));
                meta.push('\n');
            }
            fs::write(meta_path, meta)?;
            fs::write(body_path, &entry.body)?;
        }
        Ok(())
    }

    /// Load a directory written by [`HttpCache::save`].
    pub fn load(directory: &Path) -> io::Result<Self> {
        let mut cache = HttpCache::new();
        let read_dir = match fs::read_dir(directory) {
            Ok(read_dir) => read_dir,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(cache),
            Err(error) => return Err(error),
        };
        let mut paths: Vec<PathBuf> = read_dir
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.extension().and_then(|extension| extension.to_str()) == Some("meta")
            })
            .collect();
        paths.sort();
        for meta_path in paths {
            let Ok(text) = fs::read_to_string(&meta_path) else {
                continue;
            };
            let lines: Vec<&str> = text.split('\n').collect();
            if lines.len() < 8 || lines[0] != "VHE-CACHE-1" {
                continue;
            }
            let Some(url) = unescape(lines[1]) else {
                continue;
            };
            let Ok(status) = lines[2].parse::<u16>() else {
                continue;
            };
            let Ok(stored_at) = lines[3].parse::<u64>() else {
                continue;
            };
            let max_age = if lines[4] == "-" {
                None
            } else {
                match lines[4].parse::<u64>() {
                    Ok(value) => Some(value),
                    Err(_) => continue,
                }
            };
            let etag = decode_optional(lines[5]);
            let last_modified = decode_optional(lines[6]);
            let Ok(header_count) = lines[7].parse::<usize>() else {
                continue;
            };
            let mut headers = Vec::new();
            for line in lines.iter().skip(8).take(header_count) {
                if line.is_empty() {
                    continue;
                }
                let Some((name, value)) = line.split_once('\t') else {
                    continue;
                };
                if let (Some(name), Some(value)) = (unescape(name), unescape(value)) {
                    headers.push((name, value));
                }
            }
            let body_path = meta_path.with_extension("body");
            let Ok(body) = fs::read(&body_path) else {
                continue;
            };
            cache.entries.push(CacheEntry {
                url,
                status,
                headers,
                body,
                stored_at,
                max_age,
                etag,
                last_modified,
            });
        }
        Ok(cache)
    }
}

fn is_cacheable_status(status: u16) -> bool {
    matches!(status, 200 | 203 | 204 | 301 | 308)
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(existing, _)| existing.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn has_directive(cache_control: &str, directive: &str) -> bool {
    cache_control
        .split([',', ';'])
        .any(|token| token.trim().eq_ignore_ascii_case(directive))
}

fn directive_value<'a>(cache_control: &'a str, directive: &str) -> Option<&'a str> {
    for token in cache_control.split([',', ';']) {
        let Some((name, value)) = token.trim().split_once('=') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case(directive) {
            return Some(value.trim().trim_matches('"'));
        }
    }
    None
}

fn decode_optional(value: &str) -> Option<String> {
    if value == "-" { None } else { unescape(value) }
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

    fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    fn temp_dir() -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("vhe-cache-{}-{id}", std::process::id()))
    }

    #[test]
    fn computes_freshness_from_cache_control() {
        let entry = CacheEntry::from_response(
            "http://example.com/a",
            200,
            &headers(&[("Cache-Control", "public, max-age=60")]),
            b"body",
            1_000,
        )
        .unwrap();
        assert_eq!(entry.max_age, Some(60));
        assert!(entry.is_fresh(1_059));
        assert!(!entry.is_fresh(1_060));
    }

    #[test]
    fn refuses_no_store_and_uncacheable_statuses() {
        assert!(
            CacheEntry::from_response(
                "http://example.com/",
                200,
                &headers(&[("cache-control", "no-store")]),
                b"x",
                0
            )
            .is_none()
        );
        assert!(
            CacheEntry::from_response("http://example.com/", 500, &headers(&[]), b"x", 0).is_none()
        );
    }

    #[test]
    fn builds_validators_and_revalidates() {
        let mut entry = CacheEntry::from_response(
            "http://example.com/a",
            200,
            &headers(&[
                ("ETag", "\"abc\""),
                ("Last-Modified", "Wed, 21 Oct 2015 07:28:00 GMT"),
                ("Cache-Control", "max-age=10"),
            ]),
            b"body",
            100,
        )
        .unwrap();
        assert_eq!(
            entry.validators(),
            vec![
                ("If-None-Match".to_owned(), "\"abc\"".to_owned()),
                (
                    "If-Modified-Since".to_owned(),
                    "Wed, 21 Oct 2015 07:28:00 GMT".to_owned()
                )
            ]
        );
        entry.revalidated(
            &headers(&[("Cache-Control", "max-age=30"), ("X-New", "1")]),
            200,
        );
        assert_eq!(entry.max_age, Some(30));
        assert!(entry.is_fresh(229));
        assert_eq!(header_value(&entry.headers, "x-new"), Some("1"));
    }

    #[test]
    fn cache_replaces_and_removes_entries() {
        let mut cache = HttpCache::new();
        let entry = |url: &str, body: &[u8]| {
            CacheEntry::from_response(
                url,
                200,
                &headers(&[("cache-control", "max-age=100")]),
                body,
                0,
            )
            .unwrap()
        };
        cache.store(entry("http://a/", b"one"));
        cache.store(entry("http://a/", b"two"));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get("http://a/").unwrap().body, b"two");
        assert!(cache.remove("http://a/"));
        assert!(!cache.remove("http://a/"));
    }

    #[test]
    fn persists_entries_with_binary_bodies() {
        let directory = temp_dir();
        let mut cache = HttpCache::new();
        cache.store(
            CacheEntry::from_response(
                "http://example.com/a\tb",
                200,
                &headers(&[("Content-Type", "text/plain"), ("X-Test", "a\tb")]),
                b"line\nline\0end",
                1234,
            )
            .unwrap(),
        );
        cache.save(&directory).unwrap();
        let loaded = HttpCache::load(&directory).unwrap();
        assert_eq!(loaded, cache);
        fs::remove_dir_all(&directory).ok();
    }
}
