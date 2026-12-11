//! Browser settings: small key-value store with defaults and file persistence.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use crate::{escape_field, unescape_field};

pub const KEY_HOMEPAGE: &str = "homepage";
pub const KEY_SEARCH_TEMPLATE: &str = "search_template";
pub const KEY_DOWNLOAD_DIRECTORY: &str = "download_directory";
pub const KEY_JAVASCRIPT_ENABLED: &str = "javascript_enabled";
pub const KEY_IMAGES_ENABLED: &str = "images_enabled";

/// Persistent browser settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    entries: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        let mut settings = Settings {
            entries: BTreeMap::new(),
        };
        settings
            .entries
            .insert(KEY_HOMEPAGE.to_owned(), "about:home".to_owned());
        settings.entries.insert(
            KEY_SEARCH_TEMPLATE.to_owned(),
            "http://search.vantheor/?q=%s".to_owned(),
        );
        settings
            .entries
            .insert(KEY_DOWNLOAD_DIRECTORY.to_owned(), "downloads".to_owned());
        settings
            .entries
            .insert(KEY_JAVASCRIPT_ENABLED.to_owned(), "true".to_owned());
        settings
            .entries
            .insert(KEY_IMAGES_ENABLED.to_owned(), "true".to_owned());
        settings
    }
}

impl Settings {
    pub fn new() -> Self {
        Settings::default()
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(String::as_str)
    }

    pub fn set(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.entries.insert(key.into(), value.into());
    }

    pub fn remove(&mut self, key: &str) -> bool {
        self.entries.remove(key).is_some()
    }

    pub fn get_bool(&self, key: &str) -> Option<bool> {
        match self.get(key) {
            Some("true") => Some(true),
            Some("false") => Some(false),
            _ => None,
        }
    }

    pub fn set_bool(&mut self, key: impl Into<String>, value: bool) {
        self.set(key, if value { "true" } else { "false" });
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }

    pub fn homepage(&self) -> &str {
        self.get(KEY_HOMEPAGE).unwrap_or("about:home")
    }

    pub fn search_template(&self) -> &str {
        self.get(KEY_SEARCH_TEMPLATE).unwrap_or("")
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut output = String::new();
        for (key, value) in &self.entries {
            output.push_str(&escape_field(key));
            output.push('\t');
            output.push_str(&escape_field(value));
            output.push('\n');
        }
        fs::write(path, output)
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let text = fs::read_to_string(path)?;
        let mut settings = Settings::new();
        for line in text.lines().filter(|line| !line.is_empty()) {
            let Some((key, value)) = line.split_once('\t') else {
                continue;
            };
            let (Some(key), Some(value)) = (unescape_field(key), unescape_field(value)) else {
                continue;
            };
            settings.entries.insert(key, value);
        }
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides() {
        let mut settings = Settings::new();
        assert_eq!(settings.homepage(), "about:home");
        assert_eq!(settings.get_bool(KEY_JAVASCRIPT_ENABLED), Some(true));
        settings.set(KEY_HOMEPAGE, "http://home.local");
        settings.set_bool(KEY_JAVASCRIPT_ENABLED, false);
        assert_eq!(settings.homepage(), "http://home.local");
        assert_eq!(settings.get_bool(KEY_JAVASCRIPT_ENABLED), Some(false));
        assert!(settings.remove(KEY_IMAGES_ENABLED));
    }

    #[test]
    fn persists_to_disk() {
        let mut settings = Settings::new();
        settings.set(KEY_HOMEPAGE, "http://home.local/?a=1&b=2");
        let path = std::env::temp_dir().join(format!(
            "vhe-ui-settings-{}-{}.tsv",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        settings.save(&path).unwrap();
        let loaded = Settings::load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(loaded, settings);
    }
}
