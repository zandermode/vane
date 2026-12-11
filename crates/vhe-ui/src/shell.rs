//! Renders the browser chrome as self-contained HTML for the Vantheor engine.

use crate::{Browser, escape_html};

const STYLES: &str = "\
body { margin: 0; background-color: #f2f2f5; color: #1d1d1f; font-size: 16px; }
.tabbar { background-color: #dcdce1; padding: 8px; }
.tab { display: inline-block; padding: 8px; margin: 4px; background-color: #c3c3ca; }
.tab.active { background-color: #ffffff; }
.toolbar { background-color: #ffffff; padding: 8px; }
.button { display: inline-block; padding: 8px; margin: 4px; background-color: #e8e8ec; }
.button.disabled { color: #9a9aa0; }
.address { display: inline-block; width: 520px; padding: 8px; margin: 4px; background-color: #f2f2f5; }
.bookmarks { background-color: #fafafc; padding: 8px; }
.bookmark { display: inline-block; padding: 4px 8px; margin: 4px; background-color: #ececf0; }
.status { padding: 8px; color: #5f5f66; }
.page { padding: 24px; background-color: #ffffff; }
.title { font-size: 24px; font-weight: bold; }
.muted { color: #6e6e73; }
.loading { color: #b35c00; }
";

/// Render the full browser chrome (tab strip, toolbar, bookmarks, page status).
pub fn render(browser: &Browser) -> String {
    let mut html = String::new();
    html.push_str("<!doctype html>\n<html><head><title>Vantheor Browser</title>\n<style>\n");
    html.push_str(STYLES);
    html.push_str("</style></head>\n<body>\n");

    render_tab_strip(browser, &mut html);
    render_toolbar(browser, &mut html);
    render_bookmarks(browser, &mut html);
    render_status(browser, &mut html);
    render_page(browser, &mut html);

    html.push_str("</body></html>\n");
    html
}

fn render_tab_strip(browser: &Browser, html: &mut String) {
    html.push_str("<div class=\"tabbar\">\n");
    for tab in browser.tabs.tabs() {
        let active = browser.tabs.active_id() == Some(tab.id);
        let class = if active { "tab active" } else { "tab" };
        let title = if tab.title.is_empty() {
            "New Tab"
        } else {
            &tab.title
        };
        html.push_str(&format!(
            "<span class=\"{class}\">{}</span>\n",
            escape_html(title)
        ));
    }
    html.push_str("</div>\n");
}

fn render_toolbar(browser: &Browser, html: &mut String) {
    html.push_str("<div class=\"toolbar\">\n");
    let (can_back, can_forward) = match browser.tabs.active() {
        Some(tab) => (tab.history.can_back(), tab.history.can_forward()),
        None => (false, false),
    };
    html.push_str(&button("Back", can_back));
    html.push_str(&button("Forward", can_forward));
    html.push_str(&button("Reload", browser.tabs.active().is_some()));
    html.push_str(&format!(
        "<span class=\"address\">{}</span>\n",
        escape_html(browser.address.text())
    ));
    html.push_str("</div>\n");
}

fn button(label: &str, enabled: bool) -> String {
    let class = if enabled { "button" } else { "button disabled" };
    format!("<span class=\"{class}\">{label}</span>\n")
}

fn render_bookmarks(browser: &Browser, html: &mut String) {
    if browser.bookmarks.is_empty() {
        return;
    }
    html.push_str("<div class=\"bookmarks\">\n");
    for item in browser.bookmarks.items() {
        let title = if item.title.is_empty() {
            item.url.as_str()
        } else {
            item.title.as_str()
        };
        html.push_str(&format!(
            "<span class=\"bookmark\">{}</span>\n",
            escape_html(title)
        ));
    }
    html.push_str("</div>\n");
}

fn render_status(browser: &Browser, html: &mut String) {
    let active = browser.downloads.active_count();
    if active == 0 {
        return;
    }
    html.push_str(&format!(
        "<div class=\"status\">Downloads in progress: {active}</div>\n"
    ));
}

fn render_page(browser: &Browser, html: &mut String) {
    html.push_str("<div class=\"page\">\n");
    match browser.tabs.active() {
        Some(tab) => {
            let title = if tab.title.is_empty() {
                "New Tab"
            } else {
                tab.title.as_str()
            };
            html.push_str(&format!(
                "<div class=\"title\">{}</div>\n",
                escape_html(title)
            ));
            html.push_str(&format!(
                "<div class=\"muted\">{}</div>\n",
                escape_html(&tab.url)
            ));
            if tab.loading {
                html.push_str("<div class=\"loading\">Loading...</div>\n");
            }
        }
        None => html.push_str("<div class=\"muted\">No open tabs</div>\n"),
    }
    html.push_str("</div>\n");
}
