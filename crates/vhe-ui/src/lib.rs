//! Browser UI shell state: tabs, address bar, history, bookmarks, downloads and
//! settings.
//!
//! This crate is a headless model plus an HTML renderer for the chrome. It does
//! not open OS windows; [`shell::render`] produces markup that the Vantheor
//! renderer can draw.

pub mod address;
pub mod bookmark;
pub mod download;
pub mod history;
pub mod settings;
pub mod shell;
pub mod tab;

pub use address::{AddressInput, percent_encode, resolve};
pub use bookmark::{Bookmark, Bookmarks};
pub use download::{Download, DownloadManager, DownloadState};
pub use history::{History, HistoryEntry};
pub use settings::Settings;
pub use tab::{Tab, TabStrip};

/// The browser shell state shared by the UI layer and the renderer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Browser {
    pub tabs: TabStrip,
    pub bookmarks: Bookmarks,
    pub downloads: DownloadManager,
    pub settings: Settings,
    pub address: AddressInput,
}

impl Default for Browser {
    fn default() -> Self {
        Browser {
            tabs: TabStrip::new(),
            bookmarks: Bookmarks::new(),
            downloads: DownloadManager::new(),
            settings: Settings::new(),
            address: AddressInput::new(),
        }
    }
}

impl Browser {
    /// Create a browser with one tab pointing at the configured homepage.
    pub fn new() -> Self {
        let mut browser = Browser::default();
        let homepage = browser.settings.homepage().to_owned();
        browser.tabs.open();
        if let Some(tab) = browser.tabs.active_mut() {
            tab.url = homepage.clone();
            tab.title = "New Tab".to_owned();
            tab.history.navigate(homepage.clone(), "New Tab", 0);
        }
        browser.address.set_text(homepage);
        browser
    }

    /// Resolve address-bar input and navigate the active tab.
    pub fn navigate(&mut self, input: &str, now: u64) -> Option<String> {
        let url = resolve(input, self.settings.search_template())?;
        self.navigate_to(url, now)
    }

    /// Navigate the active tab (opening one when needed) to an absolute URL.
    pub fn navigate_to(&mut self, url: impl Into<String>, now: u64) -> Option<String> {
        let url = url.into();
        if self.tabs.active_id().is_none() {
            self.tabs.open();
        }
        let tab = self.tabs.active_mut()?;
        tab.url = url.clone();
        tab.title = url.clone();
        tab.loading = true;
        tab.history.navigate(url.clone(), url.clone(), now);
        self.address.set_text(url.clone());
        Some(url)
    }

    /// Apply the document title after a page finishes loading.
    pub fn finish_load(&mut self, title: impl Into<String>) -> bool {
        let title = title.into();
        let Some(tab) = self.tabs.active_mut() else {
            return false;
        };
        tab.loading = false;
        tab.title = title.clone();
        tab.history.set_current_title(title);
        true
    }

    pub fn back(&mut self) -> Option<String> {
        let tab = self.tabs.active_mut()?;
        let url = tab.history.back()?.url.clone();
        tab.url = url.clone();
        tab.loading = true;
        self.address.set_text(url.clone());
        Some(url)
    }

    pub fn forward(&mut self) -> Option<String> {
        let tab = self.tabs.active_mut()?;
        let url = tab.history.forward()?.url.clone();
        tab.url = url.clone();
        tab.loading = true;
        self.address.set_text(url.clone());
        Some(url)
    }

    /// Reload the current location; the host performs the actual fetch.
    pub fn reload(&mut self) -> Option<String> {
        let tab = self.tabs.active_mut()?;
        if tab.url.is_empty() {
            return None;
        }
        tab.loading = true;
        self.address.set_text(tab.url.clone());
        Some(tab.url.clone())
    }

    pub fn close_active(&mut self) -> Option<Tab> {
        let id = self.tabs.active_id()?;
        let removed = self.tabs.close(id);
        if let Some(tab) = self.tabs.active() {
            self.address.set_text(tab.url.clone());
        } else {
            self.address.clear();
        }
        removed
    }

    /// Bookmark the active tab, using its URL as the title when untitled.
    pub fn bookmark_active(&mut self, now: u64) -> bool {
        let Some(tab) = self.tabs.active() else {
            return false;
        };
        if tab.url.is_empty() {
            return false;
        }
        let title = if tab.title.is_empty() {
            tab.url.clone()
        } else {
            tab.title.clone()
        };
        self.bookmarks.add(title, tab.url.clone(), now)
    }

    pub fn open_bookmark(&mut self, url: &str, now: u64) -> Option<String> {
        let url = url.to_owned();
        self.navigate_to(url, now)
    }
}

/// Escape text for HTML text nodes and quoted attributes.
pub(crate) fn escape_html(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&#39;"),
            other => output.push(other),
        }
    }
    output
}

fn escape_field(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => output.push_str("\\\\"),
            '\t' => output.push_str("\\t"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            other => output.push(other),
        }
    }
    output
}

fn unescape_field(text: &str) -> Option<String> {
    let mut output = String::with_capacity(text.len());
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            output.push(character);
            continue;
        }
        match characters.next()? {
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

    #[test]
    fn new_browser_has_homepage_tab() {
        let browser = Browser::new();
        assert_eq!(browser.tabs.len(), 1);
        let tab = browser.tabs.active().unwrap();
        assert_eq!(tab.url, "about:home");
        assert_eq!(browser.address.text(), "about:home");
    }

    #[test]
    fn navigates_and_moves_through_history() {
        let mut browser = Browser::new();
        browser.navigate_to("http://a.test", 1).unwrap();
        browser.navigate_to("http://b.test", 2).unwrap();
        browser.finish_load("B page");
        assert_eq!(browser.tabs.active().unwrap().title, "B page");

        assert_eq!(browser.back().unwrap(), "http://a.test");
        assert_eq!(browser.address.text(), "http://a.test");
        assert_eq!(browser.forward().unwrap(), "http://b.test");
        assert!(browser.forward().is_none());
        assert_eq!(browser.reload().unwrap(), "http://b.test");
        assert!(browser.tabs.active().unwrap().loading);
    }

    #[test]
    fn address_input_searches_and_navigates() {
        let mut browser = Browser::new();
        browser.navigate("example.com", 5).unwrap();
        assert_eq!(browser.tabs.active().unwrap().url, "http://example.com");
        browser.navigate("hello world", 6).unwrap();
        assert_eq!(
            browser.tabs.active().unwrap().url,
            "http://search.vantheor/?q=hello%20world"
        );
    }

    #[test]
    fn bookmarks_active_tab_and_opens_it() {
        let mut browser = Browser::new();
        browser.navigate_to("http://example.com", 1).unwrap();
        browser.finish_load("Example");
        assert!(browser.bookmark_active(2));
        assert!(browser.bookmarks.contains("http://example.com"));

        browser.close_active();
        assert!(browser.tabs.active().is_none());
        browser.open_bookmark("http://example.com", 3).unwrap();
        assert_eq!(browser.tabs.active().unwrap().url, "http://example.com");
    }

    #[test]
    fn closing_the_last_tab_clears_the_address_bar() {
        let mut browser = Browser::new();
        browser.close_active();
        assert!(browser.tabs.is_empty());
        assert!(browser.address.text().is_empty());
    }

    #[test]
    fn shell_escapes_titles() {
        let mut browser = Browser::new();
        browser.navigate_to("http://x.test", 1).unwrap();
        browser.finish_load("<script>alert(1)</script>");
        let html = shell::render(&browser);
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("http://x.test"));
    }
}
