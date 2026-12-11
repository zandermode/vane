//! Address-bar text editing and URL/search resolution.

/// Editable address-bar contents with a byte cursor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddressInput {
    text: String,
    cursor: usize,
}

impl AddressInput {
    pub fn new() -> Self {
        AddressInput::default()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.text.len();
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    /// Insert text at the cursor.
    pub fn insert(&mut self, input: &str) {
        if !self.text.is_char_boundary(self.cursor) {
            self.cursor = self.text.len();
        }
        self.text.insert_str(self.cursor, input);
        self.cursor += input.len();
    }

    /// Delete the character before the cursor.
    pub fn backspace(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let start = self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(index, _)| index)
            .unwrap_or(0);
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
        true
    }

    /// Delete the character after the cursor.
    pub fn delete(&mut self) -> bool {
        if self.cursor >= self.text.len() {
            return false;
        }
        let end = self.text[self.cursor..]
            .char_indices()
            .nth(1)
            .map(|(index, _)| self.cursor + index)
            .unwrap_or(self.text.len());
        self.text.replace_range(self.cursor..end, "");
        true
    }

    /// Move the cursor left by one character.
    pub fn move_left(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor = self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(index, _)| index)
            .unwrap_or(0);
        true
    }

    /// Move the cursor right by one character.
    pub fn move_right(&mut self) -> bool {
        if self.cursor >= self.text.len() {
            return false;
        }
        self.cursor = self.text[self.cursor..]
            .char_indices()
            .nth(1)
            .map(|(index, _)| self.cursor + index)
            .unwrap_or(self.text.len());
        true
    }
}

/// Resolve address-bar input into a navigable URL.
///
/// - `http://` / `https://` input is used verbatim.
/// - Host-like input (no spaces, contains a dot or is `localhost`, optionally
///   with a path/port) is prefixed with `http://`.
/// - Anything else becomes a search query using `search_template`, where `%s`
///   is replaced by the percent-encoded query.
pub fn resolve(input: &str, search_template: &str) -> Option<String> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    if input.starts_with("http://") || input.starts_with("https://") {
        return Some(input.to_owned());
    }
    if looks_like_host(input) {
        return Some(format!("http://{input}"));
    }
    Some(search_template.replacen("%s", &percent_encode(input), 1))
}

fn looks_like_host(input: &str) -> bool {
    if input.contains(char::is_whitespace) {
        return false;
    }
    let authority = input.split(['/', '?', '#']).next().unwrap_or(input);
    let host = authority.split(':').next().unwrap_or(authority);
    host == "localhost" || (host.contains('.') && !host.starts_with('.') && !host.ends_with('.'))
}

/// Percent-encode everything except RFC 3986 unreserved characters.
pub fn percent_encode(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            output.push(byte as char);
        } else {
            output.push('%');
            output.push_str(&format!("{byte:02X}"));
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEMPLATE: &str = "http://search.local/?q=%s";

    #[test]
    fn edits_text_at_cursor() {
        let mut input = AddressInput::new();
        input.insert("abc");
        assert!(input.move_left());
        assert!(input.move_left());
        input.insert("X");
        assert_eq!(input.text(), "aXbc");
        assert_eq!(input.cursor(), 2);
        assert!(input.backspace());
        assert_eq!(input.text(), "abc");
        assert!(input.delete());
        assert_eq!(input.text(), "ac");
        assert!(input.move_right());
        assert!(!input.move_right());
    }

    #[test]
    fn resolves_urls_search_and_localhost() {
        assert_eq!(
            resolve("http://example.com/a", TEMPLATE).unwrap(),
            "http://example.com/a"
        );
        assert_eq!(
            resolve("example.com/a", TEMPLATE).unwrap(),
            "http://example.com/a"
        );
        assert_eq!(
            resolve("localhost:8080/x", TEMPLATE).unwrap(),
            "http://localhost:8080/x"
        );
        assert_eq!(
            resolve("rust language", TEMPLATE).unwrap(),
            "http://search.local/?q=rust%20language"
        );
        assert!(resolve("   ", TEMPLATE).is_none());
    }

    #[test]
    fn encodes_special_characters() {
        assert_eq!(percent_encode("a b&c=d"), "a%20b%26c%3Dd");
    }
}
