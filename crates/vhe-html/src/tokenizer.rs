//! HTML tokenizer for the Phase 1 pipeline.
//!
//! The state machine covers the constructs the engine currently understands:
//! tags with attributes, comments, doctypes, character references, and raw
//! text elements (`style`, `script`, `title`, `textarea`). It does not claim
//! HTML5 conformance; the compatibility report tracks the remaining gaps.

use crate::dom::Attribute;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Doctype {
        name: String,
    },
    StartTag {
        name: String,
        attributes: Vec<Attribute>,
        self_closing: bool,
    },
    EndTag {
        name: String,
    },
    Comment(String),
    Characters(String),
    Eof,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RawMode {
    /// Script/style content: characters are kept verbatim.
    Raw,
    /// Title/textarea content: character references are decoded.
    Rcdata,
}

pub struct Tokenizer {
    input: Vec<char>,
    pos: usize,
    raw: Option<(String, RawMode)>,
}

impl Tokenizer {
    pub fn new(input: &str) -> Self {
        Self {
            input: input.chars().collect(),
            pos: 0,
            raw: None,
        }
    }

    pub fn tokenize(mut self) -> Vec<Token> {
        let mut tokens = Vec::new();
        loop {
            let token = self.next_token();
            if token == Token::Eof {
                break;
            }
            tokens.push(token);
        }
        tokens
    }

    pub fn next_token(&mut self) -> Token {
        if let Some((tag, mode)) = self.raw.clone() {
            if self.at_raw_end(&tag) {
                self.raw = None;
                self.consume_raw_end(&tag);
                return Token::EndTag { name: tag };
            }
            let start = self.pos;
            while self.pos < self.input.len() && !self.at_raw_end(&tag) {
                self.pos += 1;
            }
            if self.pos > start {
                let text: String = self.input[start..self.pos].iter().collect();
                let text = if mode == RawMode::Rcdata {
                    decode_entities(&text)
                } else {
                    text
                };
                return Token::Characters(text);
            }
            self.raw = None;
        }

        if self.pos >= self.input.len() {
            return Token::Eof;
        }

        if self.starts_with("<!--") {
            self.pos += 4;
            let start = self.pos;
            while self.pos + 2 < self.input.len() && !self.starts_with("-->") {
                self.pos += 1;
            }
            let content: String = self.input[start..self.pos].iter().collect();
            if self.starts_with("-->") {
                self.pos += 3;
            } else {
                self.pos = self.input.len();
            }
            return Token::Comment(content);
        }

        if self.starts_with_ignore_ascii_case("<!doctype") {
            self.pos += "<!doctype".len();
            let name = self.read_until('>');
            let name = name
                .split_whitespace()
                .next()
                .unwrap_or("html")
                .to_ascii_lowercase();
            return Token::Doctype { name };
        }

        if self.starts_with("<!") || self.starts_with("<?") {
            self.pos += 2;
            let content = self.read_until('>');
            return Token::Comment(content);
        }

        if self.starts_with("</")
            && matches!(self.peek_at(2), Some(character) if character.is_ascii_alphabetic())
        {
            self.pos += 2;
            let name = self.read_tag_name().to_ascii_lowercase();
            self.read_until('>');
            return Token::EndTag { name };
        }

        if self.peek() == Some('<')
            && matches!(self.peek_at(1), Some(character) if character.is_ascii_alphabetic())
        {
            return self.parse_start_tag();
        }

        let mut text = String::new();
        while let Some(character) = self.peek() {
            if self.at_tag_open() {
                break;
            }
            text.push(character);
            self.pos += 1;
        }
        if text.is_empty() {
            if self.pos >= self.input.len() {
                return Token::Eof;
            }
            text.push(self.input[self.pos]);
            self.pos += 1;
        }
        Token::Characters(decode_entities(&text))
    }

    fn parse_start_tag(&mut self) -> Token {
        self.pos += 1;
        let name = self.read_tag_name().to_ascii_lowercase();
        let mut attributes: Vec<Attribute> = Vec::new();
        let mut self_closing = false;
        loop {
            self.skip_whitespace();
            match self.peek() {
                None => break,
                Some('>') => {
                    self.pos += 1;
                    break;
                }
                Some('/') => {
                    if self.peek_at(1) == Some('>') {
                        self.pos += 2;
                        self_closing = true;
                        break;
                    }
                    self.pos += 1;
                }
                Some(_) => {
                    let attribute_name = self.read_attribute_name();
                    if attribute_name.is_empty() {
                        self.pos += 1;
                        continue;
                    }
                    self.skip_whitespace();
                    let mut value = String::new();
                    if self.peek() == Some('=') {
                        self.pos += 1;
                        self.skip_whitespace();
                        value = match self.peek() {
                            Some(quote @ ('"' | '\'')) => {
                                self.pos += 1;
                                let mut raw = String::new();
                                while let Some(character) = self.peek() {
                                    if character == quote {
                                        self.pos += 1;
                                        break;
                                    }
                                    raw.push(character);
                                    self.pos += 1;
                                }
                                decode_entities(&raw)
                            }
                            _ => {
                                let mut raw = String::new();
                                while let Some(character) = self.peek() {
                                    if character.is_whitespace() || character == '>' {
                                        break;
                                    }
                                    raw.push(character);
                                    self.pos += 1;
                                }
                                decode_entities(&raw)
                            }
                        };
                    }
                    if !attributes
                        .iter()
                        .any(|attribute| attribute.name == attribute_name)
                    {
                        attributes.push(Attribute {
                            name: attribute_name,
                            value,
                        });
                    }
                }
            }
        }

        if matches!(name.as_str(), "style" | "script" | "xmp") {
            self.raw = Some((name.clone(), RawMode::Raw));
        } else if matches!(name.as_str(), "title" | "textarea") {
            self.raw = Some((name.clone(), RawMode::Rcdata));
        }

        Token::StartTag {
            name,
            attributes,
            self_closing,
        }
    }

    fn read_tag_name(&mut self) -> String {
        let mut name = String::new();
        while let Some(character) = self.peek() {
            if character.is_whitespace() || matches!(character, '/' | '>' | '<') {
                break;
            }
            name.push(character);
            self.pos += 1;
        }
        name
    }

    fn read_attribute_name(&mut self) -> String {
        let mut name = String::new();
        while let Some(character) = self.peek() {
            if character.is_whitespace() || matches!(character, '=' | '/' | '>' | '<') {
                break;
            }
            name.push(character.to_ascii_lowercase());
            self.pos += 1;
        }
        name
    }

    fn read_until(&mut self, terminator: char) -> String {
        let mut output = String::new();
        while let Some(character) = self.peek() {
            self.pos += 1;
            if character == terminator {
                break;
            }
            output.push(character);
        }
        output
    }

    fn skip_whitespace(&mut self) {
        while let Some(character) = self.peek() {
            if !character.is_whitespace() {
                break;
            }
            self.pos += 1;
        }
    }

    fn at_tag_open(&self) -> bool {
        if self.peek() != Some('<') {
            return false;
        }
        match self.peek_at(1) {
            Some(character) if character.is_ascii_alphabetic() => true,
            Some('/') => {
                matches!(self.peek_at(2), Some(character) if character.is_ascii_alphabetic())
            }
            Some('!') | Some('?') => true,
            _ => false,
        }
    }

    fn at_raw_end(&self, tag: &str) -> bool {
        if self.peek() != Some('<') || self.peek_at(1) != Some('/') {
            return false;
        }
        let start = self.pos + 2;
        if start + tag.len() > self.input.len() {
            return false;
        }
        for (offset, expected) in tag.chars().enumerate() {
            let actual = self.input[start + offset];
            if actual.to_ascii_lowercase() != expected {
                return false;
            }
        }
        match self.input.get(start + tag.len()) {
            None => true,
            Some(character) => character.is_whitespace() || *character == '>',
        }
    }

    fn consume_raw_end(&mut self, tag: &str) {
        self.pos += 2 + tag.len();
        self.read_until('>');
    }

    fn peek(&self) -> Option<char> {
        self.input.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.input.get(self.pos + offset).copied()
    }

    fn starts_with(&self, prefix: &str) -> bool {
        prefix
            .chars()
            .enumerate()
            .all(|(offset, expected)| self.peek_at(offset) == Some(expected))
    }

    fn starts_with_ignore_ascii_case(&self, prefix: &str) -> bool {
        prefix.chars().enumerate().all(|(offset, expected)| {
            self.peek_at(offset)
                .is_some_and(|actual| actual.eq_ignore_ascii_case(&expected))
        })
    }
}

fn decode_entities(input: &str) -> String {
    let characters: Vec<char> = input.chars().collect();
    let mut output = String::new();
    let mut index = 0;
    while index < characters.len() {
        if characters[index] == '&' {
            let limit = (index + 34).min(characters.len());
            if let Some(end) = (index + 1..limit).find(|candidate| characters[*candidate] == ';') {
                let entity: String = characters[index + 1..end].iter().collect();
                if let Some(decoded) = decode_entity(&entity) {
                    output.push(decoded);
                    index = end + 1;
                    continue;
                }
            }
        }
        output.push(characters[index]);
        index += 1;
    }
    output
}

fn decode_entity(entity: &str) -> Option<char> {
    let named = match entity {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" => '\u{a9}',
        "reg" => '\u{ae}',
        "hellip" => '\u{2026}',
        "mdash" => '\u{2014}',
        "ndash" => '\u{2013}',
        _ => {
            let code = if let Some(hex) = entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
            {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                let decimal = entity.strip_prefix('#')?;
                decimal.parse::<u32>().ok()?
            };
            char::from_u32(code)?
        }
    };
    Some(named)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag_name(token: &Token) -> &str {
        match token {
            Token::StartTag { name, .. } | Token::EndTag { name } => name,
            _ => panic!("not a tag"),
        }
    }

    #[test]
    fn tokenizes_a_document() {
        let tokens = Tokenizer::new(
            "<!DOCTYPE html><html><head><title>T</title></head><body><h1 class=x>Hi</h1></body></html>",
        )
        .tokenize();
        assert_eq!(
            tokens[0],
            Token::Doctype {
                name: "html".to_owned()
            }
        );
        assert_eq!(tag_name(&tokens[1]), "html");
        assert_eq!(tag_name(&tokens[2]), "head");
        assert_eq!(tag_name(&tokens[3]), "title");
        assert_eq!(tokens[4], Token::Characters("T".to_owned()));
        assert_eq!(tag_name(&tokens[5]), "title");
        assert!(tokens.iter().any(
            |token| matches!(token, Token::StartTag { name, attributes, .. }
            if name == "h1" && attributes[0].value == "x")
        ));
    }

    #[test]
    fn parses_quoted_unquoted_and_boolean_attributes() {
        let tokens = Tokenizer::new("<div id='a' data-x=1 hidden class=\"b c\"></div>").tokenize();
        let Token::StartTag { attributes, .. } = &tokens[0] else {
            panic!("expected start tag");
        };
        assert_eq!(attributes[0].name, "id");
        assert_eq!(attributes[0].value, "a");
        assert_eq!(attributes[1].name, "data-x");
        assert_eq!(attributes[1].value, "1");
        assert_eq!(attributes[2].name, "hidden");
        assert_eq!(attributes[2].value, "");
        assert_eq!(attributes[3].value, "b c");
    }

    #[test]
    fn decodes_character_references() {
        let tokens = Tokenizer::new("a &amp; b &lt;c&gt; &#65; &#x42; &unknown;").tokenize();
        assert_eq!(
            tokens[0],
            Token::Characters("a & b <c> A B &unknown;".to_owned())
        );
    }

    #[test]
    fn keeps_raw_style_content_verbatim() {
        let tokens = Tokenizer::new("<style>a > b { color: #fff; }</style><p>x</p>").tokenize();
        assert_eq!(
            tokens[1],
            Token::Characters("a > b { color: #fff; }".to_owned())
        );
        assert_eq!(tag_name(&tokens[2]), "style");
        assert_eq!(tag_name(&tokens[3]), "p");
    }

    #[test]
    fn emits_comments_and_self_closing_tags() {
        let tokens = Tokenizer::new("<!-- note --><img src=x />").tokenize();
        assert_eq!(tokens[0], Token::Comment(" note ".to_owned()));
        assert!(
            matches!(&tokens[1], Token::StartTag { name, self_closing: true, .. } if name == "img")
        );
    }

    #[test]
    fn treats_stray_less_than_as_text() {
        let tokens = Tokenizer::new("1 < 2 and 3 > 2").tokenize();
        assert_eq!(tokens[0], Token::Characters("1 < 2 and 3 > 2".to_owned()));
    }
}
