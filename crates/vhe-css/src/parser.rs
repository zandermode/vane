//! CSS parser building selector lists and declaration blocks on top of the
//! tokenizer. At-rules are skipped and counted rather than partially applied;
//! media queries and `@supports` are recorded as unsupported in Phase 1.

use crate::tokenizer::{Token, tokenize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Specificity {
    pub id: u32,
    pub class: u32,
    pub tag: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Combinator {
    Descendant,
    Child,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttributeSelector {
    pub name: String,
    pub operator: Option<String>,
    pub value: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct CompoundSelector {
    pub tag: Option<String>,
    pub universal: bool,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub attributes: Vec<AttributeSelector>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selector {
    pub compounds: Vec<CompoundSelector>,
    pub combinators: Vec<Combinator>,
    pub specificity: Specificity,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ValueComponent {
    Ident(String),
    String(String),
    Url(String),
    Hash(String),
    Number(f64),
    Dimension(f64, String),
    Percentage(f64),
    Function(String, Vec<ValueComponent>),
    Comma,
    Delim(char),
}

impl ValueComponent {
    pub fn as_ident(&self) -> Option<&str> {
        match self {
            ValueComponent::Ident(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            ValueComponent::Number(value) => Some(*value),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Declaration {
    pub property: String,
    pub values: Vec<ValueComponent>,
    pub important: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub selectors: Vec<Selector>,
    pub declarations: Vec<Declaration>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleSheet {
    pub rules: Vec<Rule>,
    pub skipped_at_rules: usize,
}

pub fn parse_stylesheet(input: &str) -> StyleSheet {
    let tokens = tokenize(input);
    let mut rules = Vec::new();
    let mut skipped_at_rules = 0;
    let mut index = 0;
    loop {
        while matches!(
            tokens.get(index),
            Some(Token::Whitespace) | Some(Token::Semicolon) | Some(Token::Cdo) | Some(Token::Cdc)
        ) {
            index += 1;
        }
        match tokens.get(index) {
            None | Some(Token::Eof) => break,
            Some(Token::AtKeyword(_)) => {
                skipped_at_rules += 1;
                skip_at_rule(&tokens, &mut index);
            }
            Some(Token::BraceClose) => index += 1,
            _ => {
                let selectors = parse_selector_list(&tokens, &mut index);
                if matches!(tokens.get(index), Some(Token::BraceOpen)) {
                    index += 1;
                    let declarations = parse_declarations_from(&tokens, &mut index, true);
                    if !selectors.is_empty() && !declarations.is_empty() {
                        rules.push(Rule {
                            selectors,
                            declarations,
                        });
                    }
                } else {
                    index += 1;
                }
            }
        }
    }
    StyleSheet {
        rules,
        skipped_at_rules,
    }
}

/// Parses a standalone declaration list such as the contents of a `style`
/// attribute. Does not require an enclosing brace block.
pub fn parse_declarations(input: &str) -> Vec<Declaration> {
    let tokens = tokenize(input);
    let mut index = 0;
    parse_declarations_from(&tokens, &mut index, false)
}

fn skip_at_rule(tokens: &[Token], index: &mut usize) {
    *index += 1;
    loop {
        match tokens.get(*index) {
            None | Some(Token::Eof) => return,
            Some(Token::Semicolon) => {
                *index += 1;
                return;
            }
            Some(Token::BraceOpen) => {
                skip_block(tokens, index);
                return;
            }
            _ => *index += 1,
        }
    }
}

fn skip_block(tokens: &[Token], index: &mut usize) {
    let mut depth = 0usize;
    while let Some(token) = tokens.get(*index) {
        match token {
            Token::BraceOpen => depth += 1,
            Token::BraceClose => {
                *index += 1;
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return;
                }
                continue;
            }
            Token::Eof => return,
            _ => {}
        }
        *index += 1;
    }
}

fn parse_selector_list(tokens: &[Token], index: &mut usize) -> Vec<Selector> {
    let mut selectors = Vec::new();
    let mut current = Vec::new();
    let mut depth = 0i32;
    while let Some(token) = tokens.get(*index) {
        match token {
            Token::Eof | Token::BraceOpen => break,
            Token::Comma if depth == 0 => {
                *index += 1;
                if let Some(selector) = parse_complex_selector(&current) {
                    selectors.push(selector);
                }
                current.clear();
            }
            Token::ParenOpen | Token::BracketOpen => {
                depth += 1;
                current.push(token.clone());
                *index += 1;
            }
            Token::ParenClose | Token::BracketClose => {
                depth -= 1;
                current.push(token.clone());
                *index += 1;
            }
            other => {
                current.push(other.clone());
                *index += 1;
            }
        }
    }
    if !current.is_empty() {
        if let Some(selector) = parse_complex_selector(&current) {
            selectors.push(selector);
        }
    }
    selectors
}

fn parse_complex_selector(tokens: &[Token]) -> Option<Selector> {
    let mut compounds = Vec::new();
    let mut combinators = Vec::new();
    let mut pending_combinator: Option<Combinator> = None;
    let mut index = 0;
    loop {
        let mut saw_whitespace = false;
        while matches!(tokens.get(index), Some(Token::Whitespace)) {
            saw_whitespace = true;
            index += 1;
        }
        if index >= tokens.len() {
            break;
        }
        if matches!(tokens.get(index), Some(Token::Delim('>'))) {
            pending_combinator = Some(Combinator::Child);
            index += 1;
            continue;
        }
        if let Some(compound) = parse_compound_selector(tokens, &mut index) {
            if compounds.is_empty() {
                if pending_combinator.is_some() {
                    return None;
                }
            } else {
                let combinator = pending_combinator.take().unwrap_or(Combinator::Descendant);
                let _ = saw_whitespace;
                combinators.push(combinator);
            }
            compounds.push(compound);
            pending_combinator = None;
        } else {
            index += 1;
        }
    }
    if compounds.is_empty() {
        return None;
    }
    let mut specificity = Specificity::default();
    for compound in &compounds {
        if compound.id.is_some() {
            specificity.id += 1;
        }
        specificity.class += compound.classes.len() as u32 + compound.attributes.len() as u32;
        if compound.tag.is_some() {
            specificity.tag += 1;
        }
    }
    Some(Selector {
        compounds,
        combinators,
        specificity,
    })
}

fn parse_compound_selector(tokens: &[Token], index: &mut usize) -> Option<CompoundSelector> {
    let mut compound = CompoundSelector::default();
    let mut matched = false;
    loop {
        match tokens.get(*index) {
            Some(Token::Ident(name)) => {
                if matched {
                    // A second type selector in the same compound is invalid;
                    // stop and let the caller decide what to do.
                    break;
                }
                compound.tag = Some(name.to_ascii_lowercase());
                matched = true;
                *index += 1;
            }
            Some(Token::Delim('*')) => {
                compound.universal = true;
                matched = true;
                *index += 1;
            }
            Some(Token::Hash(name)) => {
                compound.id = Some(name.clone());
                matched = true;
                *index += 1;
            }
            Some(Token::Delim('.')) => {
                if let Some(Token::Ident(name)) = tokens.get(*index + 1) {
                    compound.classes.push(name.clone());
                    matched = true;
                    *index += 2;
                } else {
                    break;
                }
            }
            Some(Token::BracketOpen) => {
                *index += 1;
                let name = match tokens.get(*index) {
                    Some(Token::Ident(name)) => name.to_ascii_lowercase(),
                    _ => break,
                };
                *index += 1;
                let mut operator = None;
                let mut value = None;
                while let Some(token) = tokens.get(*index) {
                    match token {
                        Token::BracketClose => {
                            *index += 1;
                            break;
                        }
                        Token::Delim('=') => {
                            operator = Some("=".to_owned());
                            *index += 1;
                        }
                        Token::Delim('~')
                            if matches!(tokens.get(*index + 1), Some(Token::Delim('='))) =>
                        {
                            operator = Some("~=".to_owned());
                            *index += 2;
                        }
                        Token::Ident(ident) => {
                            value = Some(ident.clone());
                            *index += 1;
                        }
                        Token::String(string) => {
                            value = Some(string.clone());
                            *index += 1;
                        }
                        _ => *index += 1,
                    }
                }
                compound.attributes.push(AttributeSelector {
                    name,
                    operator,
                    value,
                });
                matched = true;
            }
            _ => break,
        }
    }
    if matched { Some(compound) } else { None }
}

fn parse_declarations_from(
    tokens: &[Token],
    index: &mut usize,
    stop_at_brace_close: bool,
) -> Vec<Declaration> {
    let mut declarations = Vec::new();
    loop {
        while matches!(
            tokens.get(*index),
            Some(Token::Whitespace) | Some(Token::Semicolon)
        ) {
            *index += 1;
        }
        match tokens.get(*index) {
            None | Some(Token::Eof) => break,
            Some(Token::BraceClose) => {
                *index += 1;
                if stop_at_brace_close {
                    break;
                }
            }
            Some(Token::AtKeyword(_)) => {
                skip_at_rule(tokens, index);
            }
            _ => {
                let property = match tokens.get(*index) {
                    Some(Token::Ident(name)) => name.to_ascii_lowercase(),
                    _ => {
                        skip_to_semicolon_or_close(tokens, index);
                        continue;
                    }
                };
                *index += 1;
                while matches!(tokens.get(*index), Some(Token::Whitespace)) {
                    *index += 1;
                }
                if !matches!(tokens.get(*index), Some(Token::Colon)) {
                    skip_to_semicolon_or_close(tokens, index);
                    continue;
                }
                *index += 1;
                let mut value_tokens = Vec::new();
                let mut depth = 0i32;
                while let Some(token) = tokens.get(*index) {
                    match token {
                        Token::Semicolon if depth == 0 => {
                            *index += 1;
                            break;
                        }
                        Token::BraceClose if depth == 0 => break,
                        Token::Eof => break,
                        Token::ParenOpen | Token::BracketOpen => {
                            depth += 1;
                            value_tokens.push(token.clone());
                            *index += 1;
                        }
                        Token::ParenClose | Token::BracketClose => {
                            depth -= 1;
                            value_tokens.push(token.clone());
                            *index += 1;
                        }
                        other => {
                            value_tokens.push(other.clone());
                            *index += 1;
                        }
                    }
                }
                let important = strip_important(&mut value_tokens);
                let values = convert_components(&value_tokens);
                if !values.is_empty() {
                    declarations.push(Declaration {
                        property,
                        values,
                        important,
                    });
                }
            }
        }
    }
    declarations
}

fn strip_important(tokens: &mut Vec<Token>) -> bool {
    let mut end = tokens.len();
    while end > 0 && matches!(tokens[end - 1], Token::Whitespace) {
        end -= 1;
    }
    if end >= 2
        && matches!(tokens[end - 2], Token::Delim('!'))
        && matches!(&tokens[end - 1], Token::Ident(name) if name.eq_ignore_ascii_case("important"))
    {
        tokens.truncate(end - 2);
        true
    } else {
        false
    }
}

fn skip_to_semicolon_or_close(tokens: &[Token], index: &mut usize) {
    while let Some(token) = tokens.get(*index) {
        match token {
            Token::Semicolon => {
                *index += 1;
                return;
            }
            Token::BraceClose | Token::Eof => return,
            _ => *index += 1,
        }
    }
}

fn convert_components(tokens: &[Token]) -> Vec<ValueComponent> {
    let mut index = 0;
    convert_until(tokens, &mut index, false)
}

fn convert_until(tokens: &[Token], index: &mut usize, stop_at_paren: bool) -> Vec<ValueComponent> {
    let mut output = Vec::new();
    while let Some(token) = tokens.get(*index) {
        match token {
            Token::ParenClose if stop_at_paren => {
                *index += 1;
                break;
            }
            Token::Whitespace | Token::ParenOpen => *index += 1,
            Token::Function(name) => {
                *index += 1;
                let arguments = convert_until(tokens, index, true);
                output.push(ValueComponent::Function(name.clone(), arguments));
            }
            Token::Ident(value) => {
                output.push(ValueComponent::Ident(value.clone()));
                *index += 1;
            }
            Token::String(value) => {
                output.push(ValueComponent::String(value.clone()));
                *index += 1;
            }
            Token::Url(value) => {
                output.push(ValueComponent::Url(value.clone()));
                *index += 1;
            }
            Token::Hash(value) => {
                output.push(ValueComponent::Hash(value.clone()));
                *index += 1;
            }
            Token::Number(value) => {
                output.push(ValueComponent::Number(*value));
                *index += 1;
            }
            Token::Dimension(value, unit) => {
                output.push(ValueComponent::Dimension(*value, unit.clone()));
                *index += 1;
            }
            Token::Percentage(value) => {
                output.push(ValueComponent::Percentage(*value));
                *index += 1;
            }
            Token::Comma => {
                output.push(ValueComponent::Comma);
                *index += 1;
            }
            Token::Delim(character) => {
                output.push(ValueComponent::Delim(*character));
                *index += 1;
            }
            _ => *index += 1,
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
        /* base typography */
        body { margin: 0; font-size: 16px; color: #202020; }
        h1, h2 { font-size: 24px !important; }
        .card > p.em { padding: 4px 8px; border: 1px solid #cccccc; }
        @media (max-width: 600px) { .narrow { display: none; } }
        [data-role="hero"] { background: rgb(16, 32, 48); }
        broken { color: ; background: }
    "#;

    #[test]
    fn parses_rules_and_skips_at_rules() {
        let sheet = parse_stylesheet(SAMPLE);
        assert_eq!(sheet.skipped_at_rules, 1);
        assert_eq!(sheet.rules.len(), 4);
        assert_eq!(sheet.rules[0].selectors.len(), 1);
        assert_eq!(sheet.rules[0].declarations.len(), 3);
        assert_eq!(sheet.rules[1].selectors.len(), 2);
        assert!(sheet.rules[1].declarations[0].important);
        assert_eq!(sheet.rules[1].declarations[0].property, "font-size");
    }

    #[test]
    fn computes_specificity_and_combinators() {
        let sheet = parse_stylesheet(".card > p.em { color: red; }");
        let selector = &sheet.rules[0].selectors[0];
        assert_eq!(selector.compounds.len(), 2);
        assert_eq!(selector.combinators, vec![Combinator::Child]);
        assert_eq!(
            selector.specificity,
            Specificity {
                id: 0,
                class: 2,
                tag: 1
            }
        );
        assert_eq!(selector.compounds[0].classes, vec!["card".to_owned()]);
        assert_eq!(selector.compounds[1].tag.as_deref(), Some("p"));
    }

    #[test]
    fn keeps_descendant_combinators() {
        let sheet = parse_stylesheet("div span { color: red; }");
        let selector = &sheet.rules[0].selectors[0];
        assert_eq!(selector.combinators, vec![Combinator::Descendant]);
        assert_eq!(selector.specificity.tag, 2);
    }

    #[test]
    fn parses_attribute_selectors() {
        let sheet = parse_stylesheet(SAMPLE);
        let selector = &sheet.rules[3].selectors[0];
        assert_eq!(selector.compounds[0].attributes.len(), 1);
        assert_eq!(selector.compounds[0].attributes[0].name, "data-role");
        assert_eq!(
            selector.compounds[0].attributes[0].value.as_deref(),
            Some("hero")
        );
        assert_eq!(selector.specificity.class, 1);
    }

    #[test]
    fn converts_value_components() {
        let sheet = parse_stylesheet(
            ".x { color: #a0b0c0; padding: 4px 8px; background: rgb(16, 32, 48); }",
        );
        let declarations = &sheet.rules[0].declarations;
        assert_eq!(
            declarations[0].values,
            vec![ValueComponent::Hash("a0b0c0".to_owned())]
        );
        assert_eq!(
            declarations[1].values,
            vec![
                ValueComponent::Dimension(4.0, "px".to_owned()),
                ValueComponent::Dimension(8.0, "px".to_owned())
            ]
        );
        match &declarations[2].values[0] {
            ValueComponent::Function(name, arguments) => {
                assert_eq!(name, "rgb");
                assert_eq!(arguments.len(), 5);
                assert_eq!(arguments[0], ValueComponent::Number(16.0));
            }
            other => panic!("expected rgb() function, got {other:?}"),
        }
    }

    #[test]
    fn standalone_declarations_parse_and_drop_invalid_entries() {
        let declarations = parse_declarations("color: #fff; broken; padding: 2px; background: ;");
        assert_eq!(declarations.len(), 2);
        assert_eq!(declarations[0].property, "color");
        assert_eq!(declarations[1].property, "padding");
    }

    #[test]
    fn malformed_stylesheet_does_not_loop() {
        let sheet = parse_stylesheet("color: red; } div { color: blue; }");
        assert_eq!(sheet.rules.len(), 1);
    }
}
