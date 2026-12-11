//! CSS Syntax Level 3 tokenizer covering the Phase 1 subset.
//!
//! Comments are dropped, whitespace collapses into a single token, and
//! unquoted `url(...)` values become a dedicated token. Escapes keep their
//! literal next character; full Unicode escape decoding is not implemented.

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Ident(String),
    Function(String),
    AtKeyword(String),
    Hash(String),
    String(String),
    Url(String),
    Delim(char),
    Number(f64),
    Percentage(f64),
    Dimension(f64, String),
    Whitespace,
    Colon,
    Semicolon,
    Comma,
    ParenOpen,
    ParenClose,
    BracketOpen,
    BracketClose,
    BraceOpen,
    BraceClose,
    Cdo,
    Cdc,
    Eof,
}

pub fn tokenize(input: &str) -> Vec<Token> {
    let mut tokenizer = Tokenizer::new(input);
    let mut tokens = Vec::new();
    loop {
        let token = tokenizer.next_token();
        let done = token == Token::Eof;
        tokens.push(token);
        if done {
            break;
        }
    }
    tokens
}

pub struct Tokenizer<'a> {
    chars: Vec<char>,
    pos: usize,
    _source: &'a str,
}

impl<'a> Tokenizer<'a> {
    pub fn new(input: &'a str) -> Self {
        Self {
            chars: input.chars().collect(),
            pos: 0,
            _source: input,
        }
    }

    fn peek(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn advance(&mut self) -> Option<char> {
        let character = self.peek(0)?;
        self.pos += 1;
        Some(character)
    }

    fn starts_with(&self, text: &str) -> bool {
        (self.pos..)
            .zip(text.chars())
            .all(|(index, expected)| self.chars.get(index) == Some(&expected))
    }

    fn skip_comments(&mut self) {
        while self.peek(0) == Some('/') && self.peek(1) == Some('*') {
            self.pos += 2;
            while self.pos < self.chars.len() {
                if self.chars[self.pos] == '*' && self.peek(1) == Some('/') {
                    self.pos += 2;
                    break;
                }
                self.pos += 1;
            }
        }
    }

    pub fn next_token(&mut self) -> Token {
        self.skip_comments();
        let character = match self.peek(0) {
            Some(character) => character,
            None => return Token::Eof,
        };
        if is_whitespace(character) {
            while matches!(self.peek(0), Some(next) if is_whitespace(next)) {
                self.pos += 1;
            }
            return Token::Whitespace;
        }
        match character {
            '"' | '\'' => {
                self.pos += 1;
                Token::String(self.consume_string(character))
            }
            '#' => {
                self.pos += 1;
                if is_name_char(self.peek(0)) {
                    Token::Hash(self.consume_name())
                } else {
                    Token::Delim('#')
                }
            }
            '@' => {
                self.pos += 1;
                if is_name_start(self.peek(0)) {
                    Token::AtKeyword(self.consume_name())
                } else {
                    Token::Delim('@')
                }
            }
            '0'..='9' => self.consume_numeric(),
            '+' => {
                if self.starts_number_at(0) {
                    self.consume_numeric()
                } else {
                    self.pos += 1;
                    Token::Delim('+')
                }
            }
            '-' => {
                if self.starts_number_at(0) {
                    self.consume_numeric()
                } else if self.starts_with("-->") {
                    self.pos += 3;
                    Token::Cdc
                } else if is_name_start(self.peek(1))
                    || self.peek(1) == Some('\\')
                    || self.peek(1) == Some('-')
                {
                    self.consume_ident_like()
                } else {
                    self.pos += 1;
                    Token::Delim('-')
                }
            }
            '.' => {
                if matches!(self.peek(1), Some(next) if next.is_ascii_digit()) {
                    self.consume_numeric()
                } else {
                    self.pos += 1;
                    Token::Delim('.')
                }
            }
            '<' => {
                if self.starts_with("<!--") {
                    self.pos += 4;
                    Token::Cdo
                } else {
                    self.pos += 1;
                    Token::Delim('<')
                }
            }
            '\\' => self.consume_ident_like(),
            ':' => {
                self.pos += 1;
                Token::Colon
            }
            ';' => {
                self.pos += 1;
                Token::Semicolon
            }
            ',' => {
                self.pos += 1;
                Token::Comma
            }
            '(' => {
                self.pos += 1;
                Token::ParenOpen
            }
            ')' => {
                self.pos += 1;
                Token::ParenClose
            }
            '[' => {
                self.pos += 1;
                Token::BracketOpen
            }
            ']' => {
                self.pos += 1;
                Token::BracketClose
            }
            '{' => {
                self.pos += 1;
                Token::BraceOpen
            }
            '}' => {
                self.pos += 1;
                Token::BraceClose
            }
            '/' => {
                self.pos += 1;
                Token::Delim('/')
            }
            other if is_name_start(Some(other)) => self.consume_ident_like(),
            other => {
                self.pos += 1;
                Token::Delim(other)
            }
        }
    }

    fn consume_name(&mut self) -> String {
        let mut output = String::new();
        while let Some(character) = self.peek(0) {
            if character == '\\' {
                self.pos += 1;
                if let Some(escaped) = self.advance() {
                    output.push(escaped);
                }
            } else if is_name_char(Some(character)) {
                output.push(character);
                self.pos += 1;
            } else {
                break;
            }
        }
        output
    }

    fn consume_ident_like(&mut self) -> Token {
        let name = self.consume_name();
        if self.peek(0) == Some('(') {
            self.pos += 1;
            if name.eq_ignore_ascii_case("url") {
                let start = self.pos;
                let mut end = start;
                while end < self.chars.len() && self.chars[end] != ')' {
                    end += 1;
                }
                let raw: String = self.chars[start..end].iter().collect();
                let trimmed = raw.trim();
                if !trimmed.contains('"') && !trimmed.contains('\'') {
                    self.pos = if end < self.chars.len() { end + 1 } else { end };
                    return Token::Url(trimmed.to_string());
                }
                self.pos = start;
            }
            return Token::Function(name);
        }
        Token::Ident(name)
    }

    fn consume_string(&mut self, quote: char) -> String {
        let mut output = String::new();
        while let Some(character) = self.advance() {
            if character == quote {
                break;
            }
            if character == '\\' {
                if let Some(escaped) = self.advance() {
                    output.push(escaped);
                }
            } else {
                output.push(character);
            }
        }
        output
    }

    fn starts_number_at(&self, offset: usize) -> bool {
        match self.peek(offset) {
            Some(character) if character.is_ascii_digit() => true,
            Some('.') => matches!(self.peek(offset + 1), Some(next) if next.is_ascii_digit()),
            Some('+') | Some('-') => match self.peek(offset + 1) {
                Some(next) if next.is_ascii_digit() => true,
                Some('.') => matches!(self.peek(offset + 2), Some(next) if next.is_ascii_digit()),
                _ => false,
            },
            _ => false,
        }
    }

    fn consume_numeric(&mut self) -> Token {
        let start = self.pos;
        if matches!(self.peek(0), Some('+') | Some('-')) {
            self.pos += 1;
        }
        while matches!(self.peek(0), Some(character) if character.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.peek(0) == Some('.')
            && matches!(self.peek(1), Some(character) if character.is_ascii_digit())
        {
            self.pos += 1;
            while matches!(self.peek(0), Some(character) if character.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(0), Some('e') | Some('E')) {
            let mut lookahead = 1;
            if matches!(self.peek(lookahead), Some('+') | Some('-')) {
                lookahead += 1;
            }
            if matches!(self.peek(lookahead), Some(character) if character.is_ascii_digit()) {
                self.pos += lookahead;
                while matches!(self.peek(0), Some(character) if character.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        let value = text.parse::<f64>().unwrap_or(0.0);
        if self.peek(0) == Some('%') {
            self.pos += 1;
            return Token::Percentage(value);
        }
        if is_name_start(self.peek(0)) {
            let unit = self.consume_name();
            return Token::Dimension(value, unit);
        }
        Token::Number(value)
    }
}

fn is_whitespace(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\r' | '\u{0c}')
}

fn is_name_start(character: Option<char>) -> bool {
    match character {
        Some(character) => {
            character.is_ascii_alphabetic() || character == '_' || !character.is_ascii()
        }
        None => false,
    }
}

fn is_name_char(character: Option<char>) -> bool {
    match character {
        Some(character) => {
            is_name_start(Some(character)) || character.is_ascii_digit() || character == '-'
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_numbers_dimensions_and_percentages() {
        assert_eq!(
            tokenize("1px"),
            vec![Token::Dimension(1.0, "px".to_owned()), Token::Eof]
        );
        assert_eq!(tokenize("50%"), vec![Token::Percentage(50.0), Token::Eof]);
        assert_eq!(
            tokenize("-2.5em"),
            vec![Token::Dimension(-2.5, "em".to_owned()), Token::Eof]
        );
        assert_eq!(tokenize("+.5"), vec![Token::Number(0.5), Token::Eof]);
        assert_eq!(tokenize("12"), vec![Token::Number(12.0), Token::Eof]);
    }

    #[test]
    fn reads_identifiers_hashes_and_at_keywords() {
        assert_eq!(
            tokenize("body"),
            vec![Token::Ident("body".to_owned()), Token::Eof]
        );
        assert_eq!(
            tokenize("#fff"),
            vec![Token::Hash("fff".to_owned()), Token::Eof]
        );
        assert_eq!(
            tokenize("--brand"),
            vec![Token::Ident("--brand".to_owned()), Token::Eof]
        );
        assert_eq!(
            tokenize("@media"),
            vec![Token::AtKeyword("media".to_owned()), Token::Eof]
        );
        assert_eq!(tokenize("@"), vec![Token::Delim('@'), Token::Eof]);
    }

    #[test]
    fn reads_functions_strings_and_urls() {
        assert_eq!(
            tokenize("rgb(1, 2, 3)"),
            vec![
                Token::Function("rgb".to_owned()),
                Token::Number(1.0),
                Token::Comma,
                Token::Whitespace,
                Token::Number(2.0),
                Token::Comma,
                Token::Whitespace,
                Token::Number(3.0),
                Token::ParenClose,
                Token::Eof,
            ]
        );
        assert_eq!(
            tokenize("url(logo.png)"),
            vec![Token::Url("logo.png".to_owned()), Token::Eof]
        );
        assert_eq!(
            tokenize("url(\"logo.png\")"),
            vec![
                Token::Function("url".to_owned()),
                Token::String("logo.png".to_owned()),
                Token::ParenClose,
                Token::Eof,
            ]
        );
        assert_eq!(
            tokenize("'it\\'s'"),
            vec![Token::String("it's".to_owned()), Token::Eof]
        );
    }

    #[test]
    fn drops_comments_and_mixed_whitespace() {
        let tokens = tokenize("a/* comment */  \n\tb");
        assert_eq!(
            tokens,
            vec![
                Token::Ident("a".to_owned()),
                Token::Whitespace,
                Token::Ident("b".to_owned()),
                Token::Eof,
            ]
        );
    }

    #[test]
    fn recognizes_cdo_and_cdc() {
        assert_eq!(tokenize("<!--"), vec![Token::Cdo, Token::Eof]);
        assert_eq!(tokenize("-->"), vec![Token::Cdc, Token::Eof]);
    }

    #[test]
    fn standalone_less_than_is_a_delimiter() {
        assert_eq!(tokenize("<"), vec![Token::Delim('<'), Token::Eof]);
    }
}
