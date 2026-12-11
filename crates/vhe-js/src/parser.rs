//! Recursive-descent parser for the Vantheor Web Engine JavaScript subset.
//!
//! Operator precedence follows ECMAScript's familiar ladder (assignment →
//! conditional → logical OR → logical AND → equality → relational → additive
//! → multiplicative → unary → call/member). Semicolons are optional before
//! `}` or end of input (a small automatic-semicolon-insertion subset).

use std::fmt;

use crate::ast::{
    AssignOp, BinaryOp, CatchClause, DeclKind, Expr, ForInit, LogicalOp, MemberProperty, Program,
    Stmt, UnaryOp, UpdateOp, VariableDeclarator,
};
use crate::lexer::{LexError, Token, TokenKind, tokenize};

/// Syntax error with a 1-based source position.
#[derive(Clone, Debug, PartialEq)]
pub struct ParseError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl fmt::Display for ParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "parse error at {}:{}: {}",
            self.line, self.column, self.message
        )
    }
}

impl std::error::Error for ParseError {}

impl From<LexError> for ParseError {
    fn from(error: LexError) -> Self {
        Self {
            message: error.message,
            line: error.line,
            column: error.column,
        }
    }
}

/// Parses `source` into a [`Program`].
pub fn parse(source: &str) -> Result<Program, ParseError> {
    let tokens = tokenize(source)?;
    let mut parser = Parser {
        tokens,
        position: 0,
    };
    parser.program()
}

struct Parser {
    tokens: Vec<Token>,
    position: usize,
}

impl Parser {
    fn current(&self) -> &Token {
        &self.tokens[self.position]
    }

    fn at(&self, kind: &TokenKind) -> bool {
        std::mem::discriminant(&self.current().kind) == std::mem::discriminant(kind)
    }

    fn advance(&mut self) -> Token {
        let token = self.tokens[self.position].clone();
        if self.position + 1 < self.tokens.len() {
            self.position += 1;
        }
        token
    }

    fn error<T>(&self, message: impl Into<String>) -> Result<T, ParseError> {
        Err(ParseError {
            message: message.into(),
            line: self.current().line,
            column: self.current().column,
        })
    }

    fn expect(&mut self, kind: &TokenKind) -> Result<Token, ParseError> {
        if self.at(kind) {
            Ok(self.advance())
        } else {
            self.error(format!(
                "expected {}, found {}",
                kind.describe(),
                self.current().kind.describe()
            ))
        }
    }

    fn expect_identifier(&mut self) -> Result<String, ParseError> {
        match self.current().kind.clone() {
            TokenKind::Identifier(name) => {
                self.advance();
                Ok(name)
            }
            other => self.error(format!("expected identifier, found {}", other.describe())),
        }
    }

    fn semicolon(&mut self) -> Result<(), ParseError> {
        if self.at(&TokenKind::Semicolon) {
            self.advance();
            Ok(())
        } else if self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof) {
            Ok(())
        } else {
            self.error(format!(
                "expected `;`, found {}",
                self.current().kind.describe()
            ))
        }
    }

    fn program(&mut self) -> Result<Program, ParseError> {
        let mut body = Vec::new();
        while !self.at(&TokenKind::Eof) {
            body.push(self.statement()?);
        }
        Ok(Program { body })
    }

    fn statement(&mut self) -> Result<Stmt, ParseError> {
        match self.current().kind.clone() {
            TokenKind::Semicolon => {
                self.advance();
                Ok(Stmt::Empty)
            }
            TokenKind::LBrace => Ok(Stmt::Block(self.block()?)),
            TokenKind::Var => self.variable_statement(DeclKind::Var),
            TokenKind::Let => self.variable_statement(DeclKind::Let),
            TokenKind::Const => self.variable_statement(DeclKind::Const),
            TokenKind::Function => self.function_declaration(),
            TokenKind::If => self.if_statement(),
            TokenKind::While => self.while_statement(),
            TokenKind::For => self.for_statement(),
            TokenKind::Return => self.return_statement(),
            TokenKind::Break => {
                self.advance();
                self.semicolon()?;
                Ok(Stmt::Break)
            }
            TokenKind::Continue => {
                self.advance();
                self.semicolon()?;
                Ok(Stmt::Continue)
            }
            TokenKind::Throw => {
                self.advance();
                let value = self.expression()?;
                self.semicolon()?;
                Ok(Stmt::Throw(value))
            }
            TokenKind::Try => self.try_statement(),
            _ => {
                let expression = self.expression()?;
                self.semicolon()?;
                Ok(Stmt::Expression(expression))
            }
        }
    }

    fn block(&mut self) -> Result<Vec<Stmt>, ParseError> {
        self.expect(&TokenKind::LBrace)?;
        let mut body = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            body.push(self.statement()?);
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(body)
    }

    fn variable_statement(&mut self, kind: DeclKind) -> Result<Stmt, ParseError> {
        self.advance();
        let declarators = self.variable_declarators()?;
        self.semicolon()?;
        Ok(Stmt::VariableDeclaration { kind, declarators })
    }

    fn variable_declarators(&mut self) -> Result<Vec<VariableDeclarator>, ParseError> {
        let mut declarators = Vec::new();
        loop {
            let name = self.expect_identifier()?;
            let init = if self.at(&TokenKind::Assign) {
                self.advance();
                Some(self.assignment()?)
            } else {
                None
            };
            declarators.push(VariableDeclarator { name, init });
            if !self.at(&TokenKind::Comma) {
                return Ok(declarators);
            }
            self.advance();
        }
    }

    fn function_declaration(&mut self) -> Result<Stmt, ParseError> {
        self.expect(&TokenKind::Function)?;
        let name = self.expect_identifier()?;
        let params = self.parameters()?;
        let body = self.block()?;
        Ok(Stmt::FunctionDeclaration { name, params, body })
    }

    fn parameters(&mut self) -> Result<Vec<String>, ParseError> {
        self.expect(&TokenKind::LParen)?;
        let mut params = Vec::new();
        if self.at(&TokenKind::RParen) {
            self.advance();
            return Ok(params);
        }
        loop {
            params.push(self.expect_identifier()?);
            if !self.at(&TokenKind::Comma) {
                break;
            }
            self.advance();
        }
        self.expect(&TokenKind::RParen)?;
        Ok(params)
    }

    fn if_statement(&mut self) -> Result<Stmt, ParseError> {
        self.expect(&TokenKind::If)?;
        self.expect(&TokenKind::LParen)?;
        let test = self.expression()?;
        self.expect(&TokenKind::RParen)?;
        let consequent = Box::new(self.statement()?);
        let alternate = if self.at(&TokenKind::Else) {
            self.advance();
            Some(Box::new(self.statement()?))
        } else {
            None
        };
        Ok(Stmt::If {
            test,
            consequent,
            alternate,
        })
    }

    fn while_statement(&mut self) -> Result<Stmt, ParseError> {
        self.expect(&TokenKind::While)?;
        self.expect(&TokenKind::LParen)?;
        let test = self.expression()?;
        self.expect(&TokenKind::RParen)?;
        let body = Box::new(self.statement()?);
        Ok(Stmt::While { test, body })
    }

    fn for_statement(&mut self) -> Result<Stmt, ParseError> {
        self.expect(&TokenKind::For)?;
        self.expect(&TokenKind::LParen)?;
        let init = if self.at(&TokenKind::Semicolon) {
            self.advance();
            None
        } else if matches!(
            self.current().kind,
            TokenKind::Var | TokenKind::Let | TokenKind::Const
        ) {
            let kind = match self.current().kind {
                TokenKind::Var => DeclKind::Var,
                TokenKind::Let => DeclKind::Let,
                _ => DeclKind::Const,
            };
            self.advance();
            let declarators = self.variable_declarators()?;
            Some(ForInit::Declaration { kind, declarators })
        } else {
            let expression = self.expression()?;
            Some(ForInit::Expression(expression))
        };
        if init.is_some() {
            self.expect(&TokenKind::Semicolon)?;
        }
        let test = if self.at(&TokenKind::Semicolon) {
            None
        } else {
            Some(self.expression()?)
        };
        self.expect(&TokenKind::Semicolon)?;
        let update = if self.at(&TokenKind::RParen) {
            None
        } else {
            Some(self.expression()?)
        };
        self.expect(&TokenKind::RParen)?;
        let body = Box::new(self.statement()?);
        Ok(Stmt::For {
            init,
            test,
            update,
            body,
        })
    }

    fn return_statement(&mut self) -> Result<Stmt, ParseError> {
        self.expect(&TokenKind::Return)?;
        let value = if self.at(&TokenKind::Semicolon)
            || self.at(&TokenKind::RBrace)
            || self.at(&TokenKind::Eof)
        {
            None
        } else {
            Some(self.expression()?)
        };
        self.semicolon()?;
        Ok(Stmt::Return(value))
    }

    fn try_statement(&mut self) -> Result<Stmt, ParseError> {
        self.expect(&TokenKind::Try)?;
        let block = self.block()?;
        let handler = if self.at(&TokenKind::Catch) {
            self.advance();
            let parameter = if self.at(&TokenKind::LParen) {
                self.advance();
                let name = self.expect_identifier()?;
                self.expect(&TokenKind::RParen)?;
                name
            } else {
                return self.error("expected `(` after `catch`");
            };
            let body = self.block()?;
            Some(CatchClause { parameter, body })
        } else {
            None
        };
        let finalizer = if self.at(&TokenKind::Finally) {
            self.advance();
            Some(self.block()?)
        } else {
            None
        };
        if handler.is_none() && finalizer.is_none() {
            return self.error("`try` requires `catch` or `finally`");
        }
        Ok(Stmt::Try {
            block,
            handler,
            finalizer,
        })
    }

    fn expression(&mut self) -> Result<Expr, ParseError> {
        let first = self.assignment()?;
        if !self.at(&TokenKind::Comma) {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.at(&TokenKind::Comma) {
            self.advance();
            items.push(self.assignment()?);
        }
        Ok(Expr::Sequence(items))
    }

    fn assignment(&mut self) -> Result<Expr, ParseError> {
        let left = self.conditional()?;
        let op = match self.current().kind {
            TokenKind::Assign => Some(AssignOp::Assign),
            TokenKind::PlusAssign => Some(AssignOp::AddAssign),
            TokenKind::MinusAssign => Some(AssignOp::SubtractAssign),
            TokenKind::StarAssign => Some(AssignOp::MultiplyAssign),
            TokenKind::SlashAssign => Some(AssignOp::DivideAssign),
            TokenKind::PercentAssign => Some(AssignOp::RemainderAssign),
            _ => None,
        };
        let Some(op) = op else {
            return Ok(left);
        };
        if !is_assignable(&left) {
            return self.error("invalid assignment target");
        }
        self.advance();
        let value = self.assignment()?;
        Ok(Expr::Assignment {
            op,
            target: Box::new(left),
            value: Box::new(value),
        })
    }

    fn conditional(&mut self) -> Result<Expr, ParseError> {
        let test = self.logical_or()?;
        if !self.at(&TokenKind::Question) {
            return Ok(test);
        }
        self.advance();
        let consequent = self.assignment()?;
        self.expect(&TokenKind::Colon)?;
        let alternate = self.assignment()?;
        Ok(Expr::Conditional {
            test: Box::new(test),
            consequent: Box::new(consequent),
            alternate: Box::new(alternate),
        })
    }

    fn logical_or(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.logical_and()?;
        while self.at(&TokenKind::OrOr) {
            self.advance();
            let right = self.logical_and()?;
            left = Expr::Logical {
                op: LogicalOp::Or,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn logical_and(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.equality()?;
        while self.at(&TokenKind::AndAnd) {
            self.advance();
            let right = self.equality()?;
            left = Expr::Logical {
                op: LogicalOp::And,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn equality(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.relational()?;
        loop {
            let op = match self.current().kind {
                TokenKind::EqEq => BinaryOp::LooseEqual,
                TokenKind::NotEq => BinaryOp::LooseNotEqual,
                TokenKind::EqEqEq => BinaryOp::StrictEqual,
                TokenKind::NotEqEq => BinaryOp::StrictNotEqual,
                _ => return Ok(left),
            };
            self.advance();
            let right = self.relational()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
    }

    fn relational(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.additive()?;
        loop {
            let op = match self.current().kind {
                TokenKind::Lt => BinaryOp::LessThan,
                TokenKind::Gt => BinaryOp::GreaterThan,
                TokenKind::Le => BinaryOp::LessThanEqual,
                TokenKind::Ge => BinaryOp::GreaterThanEqual,
                TokenKind::In => BinaryOp::In,
                TokenKind::InstanceOf => BinaryOp::InstanceOf,
                _ => return Ok(left),
            };
            self.advance();
            let right = self.additive()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
    }

    fn additive(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.multiplicative()?;
        loop {
            let op = match self.current().kind {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Subtract,
                _ => return Ok(left),
            };
            self.advance();
            let right = self.multiplicative()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
    }

    fn multiplicative(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.unary()?;
        loop {
            let op = match self.current().kind {
                TokenKind::Star => BinaryOp::Multiply,
                TokenKind::Slash => BinaryOp::Divide,
                TokenKind::Percent => BinaryOp::Remainder,
                _ => return Ok(left),
            };
            self.advance();
            let right = self.unary()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
    }

    fn unary(&mut self) -> Result<Expr, ParseError> {
        let op = match self.current().kind {
            TokenKind::Not => Some(UnaryOp::Not),
            TokenKind::Minus => Some(UnaryOp::Minus),
            TokenKind::Plus => Some(UnaryOp::Plus),
            TokenKind::Typeof => Some(UnaryOp::Typeof),
            TokenKind::Void => Some(UnaryOp::Void),
            _ => None,
        };
        if let Some(op) = op {
            self.advance();
            let operand = self.unary()?;
            return Ok(Expr::Unary {
                op,
                operand: Box::new(operand),
            });
        }
        if self.at(&TokenKind::PlusPlus) || self.at(&TokenKind::MinusMinus) {
            let op = if self.at(&TokenKind::PlusPlus) {
                UpdateOp::Increment
            } else {
                UpdateOp::Decrement
            };
            self.advance();
            let target = self.unary()?;
            if !is_assignable(&target) {
                return self.error("invalid update target");
            }
            return Ok(Expr::Update {
                op,
                prefix: true,
                target: Box::new(target),
            });
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Expr, ParseError> {
        let expression = self.call_member()?;
        if self.at(&TokenKind::PlusPlus) || self.at(&TokenKind::MinusMinus) {
            if !is_assignable(&expression) {
                return self.error("invalid update target");
            }
            let op = if self.at(&TokenKind::PlusPlus) {
                UpdateOp::Increment
            } else {
                UpdateOp::Decrement
            };
            self.advance();
            return Ok(Expr::Update {
                op,
                prefix: false,
                target: Box::new(expression),
            });
        }
        Ok(expression)
    }

    fn call_member(&mut self) -> Result<Expr, ParseError> {
        let mut expression = self.primary()?;
        loop {
            if self.at(&TokenKind::Dot) {
                self.advance();
                let name = self.expect_identifier()?;
                expression = Expr::Member {
                    object: Box::new(expression),
                    property: MemberProperty::Named(name),
                };
            } else if self.at(&TokenKind::LBracket) {
                self.advance();
                let property = self.expression()?;
                self.expect(&TokenKind::RBracket)?;
                expression = Expr::Member {
                    object: Box::new(expression),
                    property: MemberProperty::Computed(Box::new(property)),
                };
            } else if self.at(&TokenKind::LParen) {
                let arguments = self.arguments()?;
                expression = Expr::Call {
                    callee: Box::new(expression),
                    arguments,
                };
            } else {
                return Ok(expression);
            }
        }
    }

    fn arguments(&mut self) -> Result<Vec<Expr>, ParseError> {
        self.expect(&TokenKind::LParen)?;
        let mut arguments = Vec::new();
        if self.at(&TokenKind::RParen) {
            self.advance();
            return Ok(arguments);
        }
        loop {
            arguments.push(self.assignment()?);
            if !self.at(&TokenKind::Comma) {
                break;
            }
            self.advance();
            if self.at(&TokenKind::RParen) {
                break;
            }
        }
        self.expect(&TokenKind::RParen)?;
        Ok(arguments)
    }

    fn primary(&mut self) -> Result<Expr, ParseError> {
        match self.current().kind.clone() {
            TokenKind::Number(value) => {
                self.advance();
                Ok(Expr::Number(value))
            }
            TokenKind::String(value) => {
                self.advance();
                Ok(Expr::String(value))
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr::Boolean(true))
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr::Boolean(false))
            }
            TokenKind::Null => {
                self.advance();
                Ok(Expr::Null)
            }
            TokenKind::This => {
                self.advance();
                Ok(Expr::This)
            }
            TokenKind::Identifier(name) => {
                self.advance();
                Ok(Expr::Identifier(name))
            }
            TokenKind::LParen => {
                self.advance();
                let expression = self.expression()?;
                self.expect(&TokenKind::RParen)?;
                Ok(expression)
            }
            TokenKind::LBracket => self.array_literal(),
            TokenKind::LBrace => self.object_literal(),
            TokenKind::Function => self.function_expression(),
            other => self.error(format!("unexpected {}", other.describe())),
        }
    }

    fn array_literal(&mut self) -> Result<Expr, ParseError> {
        self.expect(&TokenKind::LBracket)?;
        let mut elements = Vec::new();
        if self.at(&TokenKind::RBracket) {
            self.advance();
            return Ok(Expr::Array(elements));
        }
        loop {
            elements.push(self.assignment()?);
            if !self.at(&TokenKind::Comma) {
                break;
            }
            self.advance();
            if self.at(&TokenKind::RBracket) {
                break;
            }
        }
        self.expect(&TokenKind::RBracket)?;
        Ok(Expr::Array(elements))
    }

    fn object_literal(&mut self) -> Result<Expr, ParseError> {
        self.expect(&TokenKind::LBrace)?;
        let mut properties = Vec::new();
        if self.at(&TokenKind::RBrace) {
            self.advance();
            return Ok(Expr::Object(properties));
        }
        loop {
            let key = match self.current().kind.clone() {
                TokenKind::Identifier(name) => {
                    self.advance();
                    name
                }
                TokenKind::String(value) => {
                    self.advance();
                    value
                }
                TokenKind::Number(value) => {
                    self.advance();
                    crate::value::number_to_string(value)
                }
                other => {
                    return self.error(format!(
                        "expected property name, found {}",
                        other.describe()
                    ));
                }
            };
            self.expect(&TokenKind::Colon)?;
            let value = self.assignment()?;
            properties.push((key, value));
            if !self.at(&TokenKind::Comma) {
                break;
            }
            self.advance();
            if self.at(&TokenKind::RBrace) {
                break;
            }
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(Expr::Object(properties))
    }

    fn function_expression(&mut self) -> Result<Expr, ParseError> {
        self.expect(&TokenKind::Function)?;
        let name = match self.current().kind.clone() {
            TokenKind::Identifier(name) => {
                self.advance();
                Some(name)
            }
            _ => None,
        };
        let params = self.parameters()?;
        let body = self.block()?;
        Ok(Expr::Function { name, params, body })
    }
}

fn is_assignable(expression: &Expr) -> bool {
    matches!(expression, Expr::Identifier(_) | Expr::Member { .. })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_variable_declarations() {
        let program = parse("let x = 1, y; const z = 2; var w = 3;").unwrap();
        assert_eq!(program.body.len(), 3);
        match &program.body[0] {
            Stmt::VariableDeclaration { kind, declarators } => {
                assert_eq!(*kind, DeclKind::Let);
                assert_eq!(declarators.len(), 2);
                assert_eq!(declarators[0].name, "x");
                assert!(matches!(declarators[0].init, Some(Expr::Number(value)) if value == 1.0));
                assert!(declarators[1].init.is_none());
            }
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn honours_operator_precedence() {
        let program = parse("1 + 2 * 3;").unwrap();
        let Stmt::Expression(Expr::Binary { op, left, right }) = &program.body[0] else {
            panic!("expected binary expression");
        };
        assert_eq!(*op, BinaryOp::Add);
        assert!(matches!(**left, Expr::Number(value) if value == 1.0));
        let Expr::Binary { op, .. } = &**right else {
            panic!("expected right multiplication");
        };
        assert_eq!(*op, BinaryOp::Multiply);
    }

    #[test]
    fn parses_assignment_conditionals_and_calls() {
        let program = parse("x = a ? f(1) : b.c[2];").unwrap();
        let Stmt::Expression(Expr::Assignment { target, value, .. }) = &program.body[0] else {
            panic!("expected assignment");
        };
        assert!(matches!(**target, Expr::Identifier(ref name) if name == "x"));
        assert!(matches!(**value, Expr::Conditional { .. }));
    }

    #[test]
    fn parses_control_flow_and_functions() {
        let source = "
            function sum(n) {
                let total = 0;
                for (let i = 0; i < n; i++) { total += i; }
                if (total > 10) { return total; } else { return 0; }
            }
            try { sum(3); } catch (error) { error; } finally { 1; }
        ";
        let program = parse(source).unwrap();
        assert_eq!(program.body.len(), 2);
        assert!(matches!(program.body[0], Stmt::FunctionDeclaration { .. }));
        assert!(matches!(program.body[1], Stmt::Try { .. }));
    }

    #[test]
    fn parses_array_and_object_literals() {
        let program = parse("let list = [1, 2,]; let point = { x: 1, 'y': 2 };").unwrap();
        assert_eq!(program.body.len(), 2);
        let Stmt::VariableDeclaration { declarators, .. } = &program.body[0] else {
            panic!("expected declaration");
        };
        assert!(matches!(&declarators[0].init, Some(Expr::Array(items)) if items.len() == 2));
        let Stmt::VariableDeclaration { declarators, .. } = &program.body[1] else {
            panic!("expected declaration");
        };
        assert!(matches!(&declarators[0].init, Some(Expr::Object(items)) if items.len() == 2));
    }

    #[test]
    fn reports_missing_braces() {
        let error = parse("function broken( {").unwrap_err();
        assert!(error.message.contains("expected"));
        assert_eq!(error.line, 1);
    }
}
