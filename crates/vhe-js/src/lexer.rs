//! JavaScript lexer for the Vantheor Web Engine (Phase 3).
//!
//! Covers the token subset needed by the tree-walking interpreter: numbers,
//! strings, identifiers, keywords, comments and punctuators. It is not a
//! complete ECMAScript tokenizer (no template literals, regex literals or
//! Unicode escapes in identifiers yet).

use std::fmt;

/// A lexical token together with its 1-based source position.
#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    Eof,
    Identifier(String),
    Number(f64),
    String(String),

    Var,
    Let,
    Const,
    Function,
    Return,
    If,
    Else,
    While,
    For,
    Break,
    Continue,
    Throw,
    Try,
    Catch,
    Finally,
    Typeof,
    Void,
    In,
    InstanceOf,
    True,
    False,
    Null,
    This,

    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Semicolon,
    Comma,
    Dot,
    Colon,
    Question,

    Assign,
    PlusAssign,
    MinusAssign,
    StarAssign,
    SlashAssign,
    PercentAssign,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    PlusPlus,
    MinusMinus,

    EqEq,
    NotEq,
    EqEqEq,
    NotEqEq,
    Lt,
    Gt,
    Le,
    Ge,

    AndAnd,
    OrOr,
    Not,
}

impl TokenKind {
    /// Human readable description used in parser diagnostics.
    pub fn describe(&self) -> String {
        match self {
            TokenKind::Eof => "end of input".to_string(),
            TokenKind::Identifier(name) => format!("identifier `{name}`"),
            TokenKind::Number(value) => format!("number `{value}`"),
            TokenKind::String(value) => format!("string \"{value}\""),
            TokenKind::LBrace => "`{`".to_string(),
            TokenKind::RBrace => "`}`".to_string(),
            TokenKind::LParen => "`(`".to_string(),
            TokenKind::RParen => "`)`".to_string(),
            TokenKind::LBracket => "`[`".to_string(),
            TokenKind::RBracket => "`]`".to_string(),
            TokenKind::Semicolon => "`;`".to_string(),
            TokenKind::Comma => "`,`".to_string(),
            TokenKind::Dot => "`.`".to_string(),
            TokenKind::Colon => "`:`".to_string(),
            TokenKind::Question => "`?`".to_string(),
            other => format!("`{}`", other.symbol()),
        }
    }

    fn symbol(&self) -> &'static str {
        match self {
            TokenKind::Var => "var",
            TokenKind::Let => "let",
            TokenKind::Const => "const",
            TokenKind::Function => "function",
            TokenKind::Return => "return",
            TokenKind::If => "if",
            TokenKind::Else => "else",
            TokenKind::While => "while",
            TokenKind::For => "for",
            TokenKind::Break => "break",
            TokenKind::Continue => "continue",
            TokenKind::Throw => "throw",
            TokenKind::Try => "try",
            TokenKind::Catch => "catch",
            TokenKind::Finally => "finally",
            TokenKind::Typeof => "typeof",
            TokenKind::Void => "void",
            TokenKind::In => "in",
            TokenKind::InstanceOf => "instanceof",
            TokenKind::True => "true",
            TokenKind::False => "false",
            TokenKind::Null => "null",
            TokenKind::This => "this",
            TokenKind::Assign => "=",
            TokenKind::PlusAssign => "+=",
            TokenKind::MinusAssign => "-=",
            TokenKind::StarAssign => "*=",
            TokenKind::SlashAssign => "/=",
            TokenKind::PercentAssign => "%=",
            TokenKind::Plus => "+",
            TokenKind::Minus => "-",
            TokenKind::Star => "*",
            TokenKind::Slash => "/",
            TokenKind::Percent => "%",
            TokenKind::PlusPlus => "++",
            TokenKind::MinusMinus => "--",
            TokenKind::EqEq => "==",
            TokenKind::NotEq => "!=",
            TokenKind::EqEqEq => "===",
            TokenKind::NotEqEq => "!==",
            TokenKind::Lt => "<",
            TokenKind::Gt => ">",
            TokenKind::Le => "<=",
            TokenKind::Ge => ">=",
            TokenKind::AndAnd => "&&",
            TokenKind::OrOr => "||",
            TokenKind::Not => "!",
            _ => "?",
        }
    }
}

/// Lexical error with a 1-based source position.
#[derive(Clone, Debug, PartialEq)]
pub struct LexError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl fmt::Display for LexError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "lex error at {}:{}: {}",
            self.line, self.column, self.message
        )
    }
}

impl std::error::Error for LexError {}

fn keyword(identifier: &str) -> Option<TokenKind> {
    Some(match identifier {
        "var" => TokenKind::Var,
        "let" => TokenKind::Let,
        "const" => TokenKind::Const,
        "function" => TokenKind::Function,
        "return" => TokenKind::Return,
        "if" => TokenKind::If,
        "else" => TokenKind::Else,
        "while" => TokenKind::While,
        "for" => TokenKind::For,
        "break" => TokenKind::Break,
        "continue" => TokenKind::Continue,
        "throw" => TokenKind::Throw,
        "try" => TokenKind::Try,
        "catch" => TokenKind::Catch,
        "finally" => TokenKind::Finally,
        "typeof" => TokenKind::Typeof,
        "void" => TokenKind::Void,
        "in" => TokenKind::In,
        "instanceof" => TokenKind::InstanceOf,
        "true" => TokenKind::True,
        "false" => TokenKind::False,
        "null" => TokenKind::Null,
        "this" => TokenKind::This,
        _ => return None,
    })
}

struct Lexer {
    characters: Vec<char>,
    position: usize,
    line: usize,
    column: usize,
}

impl Lexer {
    fn new(source: &str) -> Self {
        Self {
            characters: source.chars().collect(),
            position: 0,
            line: 1,
            column: 1,
        }
    }

    fn peek(&self) -> Option<char> {
        self.characters.get(self.position).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.characters.get(self.position + offset).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let character = self.peek()?;
        self.position += 1;
        if character == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(character)
    }

    fn skip_trivia(&mut self) -> Result<(), LexError> {
        loop {
            match self.peek() {
                Some(character) if character.is_whitespace() => {
                    self.bump();
                }
                Some('/') if self.peek_at(1) == Some('/') => {
                    while let Some(character) = self.peek() {
                        if character == '\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                Some('/') if self.peek_at(1) == Some('*') => {
                    let (line, column) = (self.line, self.column);
                    self.bump();
                    self.bump();
                    loop {
                        match self.peek() {
                            None => {
                                return Err(LexError {
                                    message: "unterminated block comment".to_string(),
                                    line,
                                    column,
                                });
                            }
                            Some('*') if self.peek_at(1) == Some('/') => {
                                self.bump();
                                self.bump();
                                break;
                            }
                            _ => {
                                self.bump();
                            }
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn next_token(&mut self) -> Result<Token, LexError> {
        self.skip_trivia()?;
        let line = self.line;
        let column = self.column;
        let Some(character) = self.peek() else {
            return Ok(Token {
                kind: TokenKind::Eof,
                line,
                column,
            });
        };
        let kind = if character.is_ascii_digit() {
            self.number()?
        } else if character.is_ascii_alphabetic() || character == '_' || character == '$' {
            self.identifier()
        } else {
            match character {
                '\'' | '"' => self.string(character)?,
                _ => self.punctuator(line, column)?,
            }
        };
        Ok(Token { kind, line, column })
    }

    fn number(&mut self) -> Result<TokenKind, LexError> {
        let (line, column) = (self.line, self.column);
        let mut text = String::new();
        if self.peek() == Some('0') && matches!(self.peek_at(1), Some('x') | Some('X')) {
            self.bump();
            self.bump();
            let mut digits = String::new();
            while let Some(character) = self.peek() {
                if character.is_ascii_hexdigit() {
                    digits.push(character);
                    self.bump();
                } else {
                    break;
                }
            }
            if digits.is_empty() {
                return Err(LexError {
                    message: "hex literal without digits".to_string(),
                    line,
                    column,
                });
            }
            let value = u64::from_str_radix(&digits, 16).map_err(|_| LexError {
                message: "invalid hex literal".to_string(),
                line,
                column,
            })?;
            return Ok(TokenKind::Number(value as f64));
        }
        while let Some(character) = self.peek() {
            if character.is_ascii_digit() {
                text.push(character);
                self.bump();
            } else {
                break;
            }
        }
        if self.peek() == Some('.') {
            text.push('.');
            self.bump();
            while let Some(character) = self.peek() {
                if character.is_ascii_digit() {
                    text.push(character);
                    self.bump();
                } else {
                    break;
                }
            }
        }
        if matches!(self.peek(), Some('e') | Some('E')) {
            text.push('e');
            self.bump();
            if matches!(self.peek(), Some('+') | Some('-')) {
                text.push(self.bump().unwrap());
            }
            let mut digits = 0;
            while let Some(character) = self.peek() {
                if character.is_ascii_digit() {
                    text.push(character);
                    self.bump();
                    digits += 1;
                } else {
                    break;
                }
            }
            if digits == 0 {
                return Err(LexError {
                    message: "exponent without digits".to_string(),
                    line,
                    column,
                });
            }
        }
        text.parse::<f64>()
            .map(TokenKind::Number)
            .map_err(|_| LexError {
                message: format!("invalid number literal `{text}`"),
                line,
                column,
            })
    }

    fn identifier(&mut self) -> TokenKind {
        let mut text = String::new();
        while let Some(character) = self.peek() {
            if character.is_alphanumeric() || character == '_' || character == '$' {
                text.push(character);
                self.bump();
            } else {
                break;
            }
        }
        keyword(&text).unwrap_or(TokenKind::Identifier(text))
    }

    fn string(&mut self, quote: char) -> Result<TokenKind, LexError> {
        let (line, column) = (self.line, self.column);
        self.bump();
        let mut text = String::new();
        loop {
            let Some(character) = self.bump() else {
                return Err(LexError {
                    message: "unterminated string literal".to_string(),
                    line,
                    column,
                });
            };
            if character == quote {
                return Ok(TokenKind::String(text));
            }
            if character != '\\' {
                text.push(character);
                continue;
            }
            let Some(escape) = self.bump() else {
                return Err(LexError {
                    message: "unterminated escape sequence".to_string(),
                    line,
                    column,
                });
            };
            match escape {
                'n' => text.push('\n'),
                't' => text.push('\t'),
                'r' => text.push('\r'),
                'b' => text.push('\u{0008}'),
                'f' => text.push('\u{000C}'),
                'v' => text.push('\u{000B}'),
                '0' => text.push('\0'),
                '\\' => text.push('\\'),
                '\'' => text.push('\''),
                '"' => text.push('"'),
                '\n' => {}
                'x' => {
                    let high = self.bump().and_then(|c| c.to_digit(16));
                    let low = self.bump().and_then(|c| c.to_digit(16));
                    match (high, low) {
                        (Some(high), Some(low)) => {
                            text.push(char::from_u32(high * 16 + low).unwrap_or('\u{FFFD}'))
                        }
                        _ => {
                            return Err(LexError {
                                message: "invalid \\x escape".to_string(),
                                line,
                                column,
                            });
                        }
                    }
                }
                'u' => {
                    let mut value = 0u32;
                    for _ in 0..4 {
                        let Some(digit) = self.bump().and_then(|c| c.to_digit(16)) else {
                            return Err(LexError {
                                message: "invalid \\u escape".to_string(),
                                line,
                                column,
                            });
                        };
                        value = value * 16 + digit;
                    }
                    text.push(char::from_u32(value).unwrap_or('\u{FFFD}'));
                }
                other => text.push(other),
            }
        }
    }

    fn punctuator(&mut self, line: usize, column: usize) -> Result<TokenKind, LexError> {
        let first = self.bump().expect("punctuator called with a character");
        let kind = match first {
            '{' => TokenKind::LBrace,
            '}' => TokenKind::RBrace,
            '(' => TokenKind::LParen,
            ')' => TokenKind::RParen,
            '[' => TokenKind::LBracket,
            ']' => TokenKind::RBracket,
            ';' => TokenKind::Semicolon,
            ',' => TokenKind::Comma,
            '.' => TokenKind::Dot,
            ':' => TokenKind::Colon,
            '?' => TokenKind::Question,
            '+' => match self.peek() {
                Some('+') => {
                    self.bump();
                    TokenKind::PlusPlus
                }
                Some('=') => {
                    self.bump();
                    TokenKind::PlusAssign
                }
                _ => TokenKind::Plus,
            },
            '-' => match self.peek() {
                Some('-') => {
                    self.bump();
                    TokenKind::MinusMinus
                }
                Some('=') => {
                    self.bump();
                    TokenKind::MinusAssign
                }
                _ => TokenKind::Minus,
            },
            '*' => match self.peek() {
                Some('=') => {
                    self.bump();
                    TokenKind::StarAssign
                }
                _ => TokenKind::Star,
            },
            '/' => match self.peek() {
                Some('=') => {
                    self.bump();
                    TokenKind::SlashAssign
                }
                _ => TokenKind::Slash,
            },
            '%' => match self.peek() {
                Some('=') => {
                    self.bump();
                    TokenKind::PercentAssign
                }
                _ => TokenKind::Percent,
            },
            '=' => match self.peek() {
                Some('=') => {
                    self.bump();
                    match self.peek() {
                        Some('=') => {
                            self.bump();
                            TokenKind::EqEqEq
                        }
                        _ => TokenKind::EqEq,
                    }
                }
                _ => TokenKind::Assign,
            },
            '!' => match self.peek() {
                Some('=') => {
                    self.bump();
                    match self.peek() {
                        Some('=') => {
                            self.bump();
                            TokenKind::NotEqEq
                        }
                        _ => TokenKind::NotEq,
                    }
                }
                _ => TokenKind::Not,
            },
            '<' => match self.peek() {
                Some('=') => {
                    self.bump();
                    TokenKind::Le
                }
                _ => TokenKind::Lt,
            },
            '>' => match self.peek() {
                Some('=') => {
                    self.bump();
                    TokenKind::Ge
                }
                _ => TokenKind::Gt,
            },
            '&' => match self.peek() {
                Some('&') => {
                    self.bump();
                    TokenKind::AndAnd
                }
                _ => {
                    return Err(LexError {
                        message: "unexpected `&` (bitwise operators are not implemented)"
                            .to_string(),
                        line,
                        column,
                    });
                }
            },
            '|' => match self.peek() {
                Some('|') => {
                    self.bump();
                    TokenKind::OrOr
                }
                _ => {
                    return Err(LexError {
                        message: "unexpected `|` (bitwise operators are not implemented)"
                            .to_string(),
                        line,
                        column,
                    });
                }
            },
            other => {
                return Err(LexError {
                    message: format!("unexpected character `{other}`"),
                    line,
                    column,
                });
            }
        };
        Ok(kind)
    }
}

/// Tokenises `source`, always ending with [`TokenKind::Eof`].
pub fn tokenize(source: &str) -> Result<Vec<Token>, LexError> {
    let mut lexer = Lexer::new(source);
    let mut tokens = Vec::new();
    loop {
        let token = lexer.next_token()?;
        let done = token.kind == TokenKind::Eof;
        tokens.push(token);
        if done {
            return Ok(tokens);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(source: &str) -> Vec<TokenKind> {
        tokenize(source)
            .unwrap()
            .into_iter()
            .map(|token| token.kind)
            .collect()
    }

    #[test]
    fn tokenizes_arithmetic_and_punctuation() {
        assert_eq!(
            kinds("1 + 2 * (3 - 4)"),
            vec![
                TokenKind::Number(1.0),
                TokenKind::Plus,
                TokenKind::Number(2.0),
                TokenKind::Star,
                TokenKind::LParen,
                TokenKind::Number(3.0),
                TokenKind::Minus,
                TokenKind::Number(4.0),
                TokenKind::RParen,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn tokenizes_keywords_and_identifiers() {
        assert_eq!(
            kinds("let answer = true;"),
            vec![
                TokenKind::Let,
                TokenKind::Identifier("answer".to_string()),
                TokenKind::Assign,
                TokenKind::True,
                TokenKind::Semicolon,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn tokenizes_strings_with_escapes() {
        assert_eq!(
            kinds(r#""a\nb\t\u0041""#),
            vec![TokenKind::String("a\nb\tA".to_string()), TokenKind::Eof]
        );
        assert_eq!(
            kinds("'it\\'s'"),
            vec![TokenKind::String("it's".to_string()), TokenKind::Eof]
        );
    }

    #[test]
    fn tokenizes_numbers_including_hex_and_exponent() {
        assert_eq!(
            kinds("0x1F 1.5 2e3 ."),
            vec![
                TokenKind::Number(31.0),
                TokenKind::Number(1.5),
                TokenKind::Number(2000.0),
                TokenKind::Dot,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn tracks_line_and_column_across_comments() {
        let tokens = tokenize("// hi\nlet y = 1; /* block\n*/ x").unwrap();
        let x = tokens
            .iter()
            .find(|token| token.kind == TokenKind::Identifier("x".to_string()))
            .unwrap();
        assert_eq!((x.line, x.column), (3, 4));
    }

    #[test]
    fn reports_lexical_errors_with_position() {
        let error = tokenize("\"unterminated").unwrap_err();
        assert_eq!(error.line, 1);
        assert_eq!(error.column, 1);
        assert!(error.message.contains("unterminated"));
    }
}
