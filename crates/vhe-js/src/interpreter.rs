//! Tree-walking interpreter for the Vantheor Web Engine JavaScript subset.
//!
//! Scope model: each function call, block and `catch` clause gets a lexical
//! environment linked to its parent; closures capture their defining
//! environment. There is no prototype chain yet: objects and arrays own their
//! properties, and a handful of built-ins (`console`, `Math`, `Object.keys`,
//! array and string methods) are provided natively.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use vhe_html::Document;

use crate::ast::{
    AssignOp, BinaryOp, Expr, ForInit, LogicalOp, MemberProperty, Program, Stmt, UnaryOp, UpdateOp,
};
use crate::dom::{self, DomState, KIND_DOCUMENT, KIND_ELEMENT};
use crate::parser::{ParseError, parse};
use crate::value::{Env, EnvRef, Function, NativeFunction, Object, Thrown, Value};

/// A JavaScript error surfaced to the host, with source position when known.
#[derive(Clone, Debug)]
pub struct JsError {
    pub message: String,
    pub line: usize,
    pub column: usize,
    pub value: Value,
}

impl fmt::Display for JsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(formatter, "{}", self.message)
        } else {
            write!(formatter, "{}:{}: {}", self.line, self.column, self.message)
        }
    }
}

impl std::error::Error for JsError {}

impl From<ParseError> for JsError {
    fn from(error: ParseError) -> Self {
        Self {
            message: error.message,
            line: error.line,
            column: error.column,
            value: Value::Undefined,
        }
    }
}

impl From<Thrown> for JsError {
    fn from(thrown: Thrown) -> Self {
        Self {
            message: thrown.message,
            line: 0,
            column: 0,
            value: thrown.value,
        }
    }
}

enum Flow {
    Normal,
    Return(Value),
    Break,
    Continue,
}

/// Host callback invoked by the injected `__vheHost` native function.
///
/// The callback receives a method name and a JavaScript value; the returned
/// value is exposed to the script unchanged. Errors become thrown JavaScript
/// errors.
pub type HostCallback = Box<dyn FnMut(&str, &Value) -> Result<Value, String>>;

/// Interpreter state: global environment plus captured console output.
pub struct Interpreter {
    pub globals: EnvRef,
    pub output: String,
    depth: usize,
    max_depth: usize,
    steps: u64,
    max_steps: u64,
    dom: Option<DomState>,
    host: Option<HostCallback>,
    microtasks: Vec<Value>,
}

/// Tree-walking frames are relatively heavy in debug builds, so the limit is
/// kept low enough to fail with a JavaScript error before the native stack
/// overflows (including on 2 MiB test threads).
const DEFAULT_MAX_DEPTH: usize = 64;

/// Default statement budget per evaluation, guarding against runaway loops.
const DEFAULT_MAX_STEPS: u64 = 5_000_000;

impl Interpreter {
    pub fn new() -> Self {
        let globals = Env::new(None);
        install_globals(&globals);
        Self {
            globals,
            output: String::new(),
            depth: 0,
            max_depth: DEFAULT_MAX_DEPTH,
            steps: 0,
            max_steps: DEFAULT_MAX_STEPS,
            dom: None,
            host: None,
            microtasks: Vec::new(),
        }
    }

    /// Sets the per-evaluation statement budget. `0` disables the limit.
    pub fn set_max_steps(&mut self, max_steps: u64) {
        self.max_steps = max_steps;
    }

    /// Statements executed since the current evaluation started.
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// Installs the host callback used by `__vheHost`.
    pub fn set_host(&mut self, host: HostCallback) {
        self.host = Some(host);
    }

    /// Removes any installed host callback.
    pub fn clear_host(&mut self) {
        self.host = None;
    }

    /// Creates an interpreter whose global `document` is backed by `document`.
    pub fn with_document(document: Rc<RefCell<Document>>) -> Self {
        let mut interpreter = Self::new();
        interpreter.attach_document(document);
        interpreter
    }

    /// Binds (or rebinds) the global `document` to a shared arena.
    pub fn attach_document(&mut self, document: Rc<RefCell<Document>>) {
        let dom = DomState::new(document);
        Env::define(&self.globals, "document", dom.document_value());
        self.dom = Some(dom);
    }

    /// The DOM arena backing `document`, when one is attached.
    pub fn document(&self) -> Option<Rc<RefCell<Document>>> {
        self.dom.as_ref().map(|dom| dom.document.clone())
    }

    /// Reports whether DOM mutations happened since the last call.
    pub fn take_dirty(&mut self) -> bool {
        self.dom.as_mut().map(DomState::take_dirty).unwrap_or(false)
    }

    /// Runs queued `requestAnimationFrame` callbacks once and returns how many
    /// callbacks were invoked.
    pub fn flush_animation_frames(&mut self) -> Result<usize, JsError> {
        let callbacks = match self.dom.as_mut() {
            Some(dom) => dom.take_frames(),
            None => return Ok(0),
        };
        let count = callbacks.len();
        for (index, callback) in callbacks.into_iter().enumerate() {
            self.call(
                callback,
                Value::Undefined,
                vec![Value::Number(index as f64)],
            )
            .map_err(JsError::from)?;
        }
        Ok(count)
    }

    /// Queues `callback` as a microtask. Used by the Promise shim through the
    /// private `__vheDefer` global.
    pub fn enqueue_microtask(&mut self, callback: Value) {
        self.microtasks.push(callback);
    }

    /// Drains the microtask queue, including tasks queued by other tasks.
    /// Returns the number of callbacks invoked.
    pub fn run_microtasks(&mut self) -> Result<usize, JsError> {
        let mut count = 0usize;
        while !self.microtasks.is_empty() {
            let batch = std::mem::take(&mut self.microtasks);
            for callback in batch {
                self.call(callback, Value::Undefined, Vec::new())
                    .map_err(JsError::from)?;
                count += 1;
            }
        }
        Ok(count)
    }

    /// Parses and evaluates `source`, returning the last completion value.
    pub fn run(&mut self, source: &str) -> Result<Value, JsError> {
        self.steps = 0;
        let program = parse(source)?;
        self.eval_program(&program)
    }

    pub fn eval_program(&mut self, program: &Program) -> Result<Value, JsError> {
        let globals = self.globals.clone();
        let mut last = Value::Undefined;
        for statement in &program.body {
            if let Stmt::Expression(expression) = statement {
                last = self.eval_expr(expression, &globals)?;
                continue;
            }
            match self.exec_stmt(statement, &globals)? {
                Flow::Normal => {}
                Flow::Return(value) => return Ok(value),
                Flow::Break | Flow::Continue => {
                    return Err(JsError {
                        message: "illegal break or continue outside of a loop".to_string(),
                        line: 0,
                        column: 0,
                        value: Value::Undefined,
                    });
                }
            }
        }
        Ok(last)
    }

    fn exec_block(&mut self, body: &[Stmt], parent: &EnvRef) -> Result<Flow, Thrown> {
        let env = Env::new(Some(parent.clone()));
        for statement in body {
            match self.exec_stmt(statement, &env)? {
                Flow::Normal => {}
                flow => return Ok(flow),
            }
        }
        Ok(Flow::Normal)
    }

    fn exec_stmt(&mut self, statement: &Stmt, env: &EnvRef) -> Result<Flow, Thrown> {
        self.steps = self.steps.saturating_add(1);
        if self.max_steps != 0 && self.steps > self.max_steps {
            return Err(Thrown::new(Value::String(Rc::from(
                "script exceeded execution budget",
            ))));
        }
        match statement {
            Stmt::Empty => Ok(Flow::Normal),
            Stmt::Expression(expression) => {
                self.eval_expr(expression, env)?;
                Ok(Flow::Normal)
            }
            Stmt::VariableDeclaration { declarators, .. } => {
                for declarator in declarators {
                    let value = match &declarator.init {
                        Some(expression) => self.eval_expr(expression, env)?,
                        None => Value::Undefined,
                    };
                    Env::define(env, &declarator.name, value);
                }
                Ok(Flow::Normal)
            }
            Stmt::FunctionDeclaration { name, params, body } => {
                let function = Function {
                    name: Some(name.clone()),
                    params: params.clone(),
                    body: Rc::new(body.clone()),
                    env: env.clone(),
                };
                Env::define(env, name, Value::Function(Rc::new(function)));
                Ok(Flow::Normal)
            }
            Stmt::Block(body) => self.exec_block(body, env),
            Stmt::If {
                test,
                consequent,
                alternate,
            } => {
                let condition = self.eval_expr(test, env)?;
                if condition.is_truthy() {
                    self.exec_stmt(consequent, env)
                } else if let Some(alternate) = alternate {
                    self.exec_stmt(alternate, env)
                } else {
                    Ok(Flow::Normal)
                }
            }
            Stmt::While { test, body } => loop {
                let condition = self.eval_expr(test, env)?;
                if !condition.is_truthy() {
                    return Ok(Flow::Normal);
                }
                match self.exec_stmt(body, env)? {
                    Flow::Normal | Flow::Continue => {}
                    Flow::Break => return Ok(Flow::Normal),
                    Flow::Return(value) => return Ok(Flow::Return(value)),
                }
            },
            Stmt::For {
                init,
                test,
                update,
                body,
            } => {
                let loop_env = Env::new(Some(env.clone()));
                if let Some(init) = init {
                    match init {
                        ForInit::Declaration { declarators, .. } => {
                            for declarator in declarators {
                                let value = match &declarator.init {
                                    Some(expression) => self.eval_expr(expression, &loop_env)?,
                                    None => Value::Undefined,
                                };
                                Env::define(&loop_env, &declarator.name, value);
                            }
                        }
                        ForInit::Expression(expression) => {
                            self.eval_expr(expression, &loop_env)?;
                        }
                    }
                }
                loop {
                    if let Some(test) = test {
                        let condition = self.eval_expr(test, &loop_env)?;
                        if !condition.is_truthy() {
                            return Ok(Flow::Normal);
                        }
                    }
                    match self.exec_stmt(body, &loop_env)? {
                        Flow::Normal | Flow::Continue => {}
                        Flow::Break => return Ok(Flow::Normal),
                        Flow::Return(value) => return Ok(Flow::Return(value)),
                    }
                    if let Some(update) = update {
                        self.eval_expr(update, &loop_env)?;
                    }
                }
            }
            Stmt::Return(value) => {
                let value = match value {
                    Some(expression) => self.eval_expr(expression, env)?,
                    None => Value::Undefined,
                };
                Ok(Flow::Return(value))
            }
            Stmt::Break => Ok(Flow::Break),
            Stmt::Continue => Ok(Flow::Continue),
            Stmt::Throw(value) => {
                let value = self.eval_expr(value, env)?;
                Err(Thrown::new(value))
            }
            Stmt::Try {
                block,
                handler,
                finalizer,
            } => self.exec_try(block, handler.as_ref(), finalizer.as_deref(), env),
        }
    }

    fn exec_try(
        &mut self,
        block: &[Stmt],
        handler: Option<&crate::ast::CatchClause>,
        finalizer: Option<&[Stmt]>,
        env: &EnvRef,
    ) -> Result<Flow, Thrown> {
        let completed = match self.exec_block(block, env) {
            Ok(flow) => Ok(flow),
            Err(thrown) => match handler {
                Some(clause) => {
                    let scope = Env::new(Some(env.clone()));
                    Env::define(&scope, &clause.parameter, thrown.value.clone());
                    self.exec_block(&clause.body, &scope)
                }
                None => Err(thrown),
            },
        };
        if let Some(finalizer) = finalizer {
            match self.exec_block(finalizer, env) {
                Ok(Flow::Normal) => completed,
                Ok(abrupt) => Ok(abrupt),
                Err(thrown) => Err(thrown),
            }
        } else {
            completed
        }
    }

    fn eval_expr(&mut self, expression: &Expr, env: &EnvRef) -> Result<Value, Thrown> {
        match expression {
            Expr::Number(value) => Ok(Value::Number(*value)),
            Expr::String(value) => Ok(Value::string(value.clone())),
            Expr::Boolean(value) => Ok(Value::Boolean(*value)),
            Expr::Null => Ok(Value::Null),
            Expr::This => Ok(Env::get(env, "this").unwrap_or(Value::Undefined)),
            Expr::Identifier(name) => Env::get(env, name)
                .ok_or_else(|| Thrown::reference_error(format!("{name} is not defined"))),
            Expr::Array(elements) => {
                let mut items = Vec::with_capacity(elements.len());
                for element in elements {
                    items.push(self.eval_expr(element, env)?);
                }
                Ok(Value::Array(Rc::new(std::cell::RefCell::new(items))))
            }
            Expr::Object(properties) => {
                let object = Object::new();
                {
                    let mut borrowed = object.borrow_mut();
                    for (key, value) in properties {
                        let value = self.eval_expr(value, env)?;
                        borrowed.props.insert(key.clone(), value);
                    }
                }
                Ok(Value::Object(object))
            }
            Expr::Function { name, params, body } => {
                let function = Function {
                    name: name.clone(),
                    params: params.clone(),
                    body: Rc::new(body.clone()),
                    env: env.clone(),
                };
                Ok(Value::Function(Rc::new(function)))
            }
            Expr::Unary { op, operand } => {
                if matches!(op, UnaryOp::Typeof) {
                    if let Expr::Identifier(name) = &**operand {
                        return Ok(Value::string(
                            Env::get(env, name)
                                .map(|value| value.type_name())
                                .unwrap_or("undefined"),
                        ));
                    }
                }
                let value = self.eval_expr(operand, env)?;
                Ok(match op {
                    UnaryOp::Minus => Value::Number(-value.to_number()),
                    UnaryOp::Plus => Value::Number(value.to_number()),
                    UnaryOp::Not => Value::Boolean(!value.is_truthy()),
                    UnaryOp::Typeof => Value::string(value.type_name()),
                    UnaryOp::Void => Value::Undefined,
                })
            }
            Expr::Update { op, prefix, target } => {
                let current = self.read_target(target, env)?.to_number();
                let delta = match op {
                    UpdateOp::Increment => 1.0,
                    UpdateOp::Decrement => -1.0,
                };
                let updated = current + delta;
                self.write_target(target, Value::Number(updated), env)?;
                Ok(Value::Number(if *prefix { updated } else { current }))
            }
            Expr::Binary { op, left, right } => {
                let left = self.eval_expr(left, env)?;
                let right = self.eval_expr(right, env)?;
                self.apply_binary(op, &left, &right)
            }
            Expr::Logical { op, left, right } => {
                let left = self.eval_expr(left, env)?;
                match op {
                    LogicalOp::And if !left.is_truthy() => Ok(left),
                    LogicalOp::Or if left.is_truthy() => Ok(left),
                    _ => self.eval_expr(right, env),
                }
            }
            Expr::Conditional {
                test,
                consequent,
                alternate,
            } => {
                if self.eval_expr(test, env)?.is_truthy() {
                    self.eval_expr(consequent, env)
                } else {
                    self.eval_expr(alternate, env)
                }
            }
            Expr::Assignment { op, target, value } => {
                let value = if matches!(op, AssignOp::Assign) {
                    self.eval_expr(value, env)?
                } else {
                    let current = self.read_target(target, env)?;
                    let right = self.eval_expr(value, env)?;
                    let binary = match op {
                        AssignOp::AddAssign => BinaryOp::Add,
                        AssignOp::SubtractAssign => BinaryOp::Subtract,
                        AssignOp::MultiplyAssign => BinaryOp::Multiply,
                        AssignOp::DivideAssign => BinaryOp::Divide,
                        AssignOp::RemainderAssign => BinaryOp::Remainder,
                        AssignOp::Assign => unreachable!("plain assignment handled above"),
                    };
                    self.apply_binary(&binary, &current, &right)?
                };
                self.write_target(target, value.clone(), env)?;
                Ok(value)
            }
            Expr::Member { object, property } => {
                let object = self.eval_expr(object, env)?;
                let key = self.member_key(property, env)?;
                self.get_member(&object, &key)
            }
            Expr::Call { callee, arguments } => {
                let mut arguments_value = Vec::with_capacity(arguments.len());
                for argument in arguments {
                    arguments_value.push(self.eval_expr(argument, env)?);
                }
                if let Expr::Member { object, property } = &**callee {
                    let this = self.eval_expr(object, env)?;
                    let key = self.member_key(property, env)?;
                    if dom::is_event_object(&this) {
                        if let Some(value) = self.event_method(&this, &key, &arguments_value)? {
                            return Ok(value);
                        }
                    }
                    if dom::node_handle(&this).is_some() {
                        if let Some(value) = self.dom_method(&this, &key, &arguments_value)? {
                            return Ok(value);
                        }
                    }
                    if let Some(value) = call_builtin_method(&this, &key, &arguments_value)? {
                        return Ok(value);
                    }
                    let function = self.get_member(&this, &key)?;
                    self.call(function, this, arguments_value)
                } else {
                    let function = self.eval_expr(callee, env)?;
                    self.call(function, Value::Undefined, arguments_value)
                }
            }
            Expr::Sequence(items) => {
                let mut last = Value::Undefined;
                for item in items {
                    last = self.eval_expr(item, env)?;
                }
                Ok(last)
            }
        }
    }

    fn member_key(&mut self, property: &MemberProperty, env: &EnvRef) -> Result<String, Thrown> {
        match property {
            MemberProperty::Named(name) => Ok(name.clone()),
            MemberProperty::Computed(expression) => {
                Ok(self.eval_expr(expression, env)?.to_js_string())
            }
        }
    }

    fn apply_binary(
        &mut self,
        op: &BinaryOp,
        left: &Value,
        right: &Value,
    ) -> Result<Value, Thrown> {
        Ok(match op {
            BinaryOp::Add => {
                if matches!(left, Value::String(_)) || matches!(right, Value::String(_)) {
                    Value::string(format!("{}{}", left.to_js_string(), right.to_js_string()))
                } else {
                    Value::Number(left.to_number() + right.to_number())
                }
            }
            BinaryOp::Subtract => Value::Number(left.to_number() - right.to_number()),
            BinaryOp::Multiply => Value::Number(left.to_number() * right.to_number()),
            BinaryOp::Divide => Value::Number(left.to_number() / right.to_number()),
            BinaryOp::Remainder => Value::Number(left.to_number() % right.to_number()),
            BinaryOp::StrictEqual => Value::Boolean(left.strict_equals(right)),
            BinaryOp::StrictNotEqual => Value::Boolean(!left.strict_equals(right)),
            BinaryOp::LooseEqual => Value::Boolean(left.loose_equals(right)),
            BinaryOp::LooseNotEqual => Value::Boolean(!left.loose_equals(right)),
            BinaryOp::LessThan => Value::Boolean(compare(left, right, |order| order.is_lt())),
            BinaryOp::GreaterThan => Value::Boolean(compare(left, right, |order| order.is_gt())),
            BinaryOp::LessThanEqual => Value::Boolean(compare(left, right, |order| order.is_le())),
            BinaryOp::GreaterThanEqual => {
                Value::Boolean(compare(left, right, |order| order.is_ge()))
            }
            BinaryOp::In => {
                let key = left.to_js_string();
                match right {
                    Value::Object(object) => {
                        Value::Boolean(object.borrow().props.contains_key(&key))
                    }
                    Value::Array(items) => Value::Boolean(
                        key.parse::<usize>()
                            .map(|index| index < items.borrow().len())
                            .unwrap_or(key == "length"),
                    ),
                    _ => {
                        return Err(Thrown::type_error(
                            "right-hand side of `in` is not an object",
                        ));
                    }
                }
            }
            BinaryOp::InstanceOf => {
                if !matches!(right, Value::Function(_) | Value::Native(_)) {
                    return Err(Thrown::type_error(
                        "right-hand side of `instanceof` is not callable",
                    ));
                }
                // Prototype chains are not implemented yet, so no object is an
                // instance of a user constructor.
                Value::Boolean(false)
            }
        })
    }

    fn get_member(&mut self, object: &Value, key: &str) -> Result<Value, Thrown> {
        if let Some((kind, node)) = dom::node_handle(object) {
            if let Some(dom) = self.dom.as_ref() {
                if let Some(value) = dom.property(&kind, node, key) {
                    return Ok(value);
                }
            }
        }
        match object {
            Value::Undefined | Value::Null => Err(Thrown::type_error(format!(
                "Cannot read properties of {} (reading '{key}')",
                object.to_js_string()
            ))),
            Value::Object(object) => Ok(object
                .borrow()
                .props
                .get(key)
                .cloned()
                .unwrap_or(Value::Undefined)),
            Value::Array(items) => {
                if key == "length" {
                    return Ok(Value::Number(items.borrow().len() as f64));
                }
                Ok(key
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| items.borrow().get(index).cloned())
                    .unwrap_or(Value::Undefined))
            }
            Value::String(text) => {
                if key == "length" {
                    return Ok(Value::Number(text.chars().count() as f64));
                }
                Ok(key
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| text.chars().nth(index))
                    .map(|character| Value::string(character.to_string()))
                    .unwrap_or(Value::Undefined))
            }
            Value::Function(function) => Ok(if key == "name" {
                Value::string(function.name.clone().unwrap_or_default())
            } else {
                Value::Undefined
            }),
            Value::Native(native) => Ok(if key == "name" {
                Value::string(native.name)
            } else {
                Value::Undefined
            }),
            Value::Boolean(_) | Value::Number(_) => Ok(Value::Undefined),
        }
    }

    fn set_member(&mut self, object: &Value, key: &str, value: Value) -> Result<(), Thrown> {
        if let Some((kind, node)) = dom::node_handle(object) {
            if let Some(dom) = self.dom.as_mut() {
                if dom.set_property(&kind, node, key, &value) {
                    return Ok(());
                }
            }
        }
        match object {
            Value::Undefined | Value::Null => Err(Thrown::type_error(format!(
                "Cannot set properties of {} (setting '{key}')",
                object.to_js_string()
            ))),
            Value::Object(object) => {
                object.borrow_mut().props.insert(key.to_string(), value);
                Ok(())
            }
            Value::Array(items) => {
                if key == "length" {
                    let length = value.to_number();
                    if length.is_finite() && length >= 0.0 {
                        items.borrow_mut().resize(length as usize, Value::Undefined);
                    }
                } else if let Ok(index) = key.parse::<usize>() {
                    let mut items = items.borrow_mut();
                    if items.len() <= index {
                        items.resize(index + 1, Value::Undefined);
                    }
                    items[index] = value;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn read_target(&mut self, target: &Expr, env: &EnvRef) -> Result<Value, Thrown> {
        match target {
            Expr::Identifier(name) => Env::get(env, name)
                .ok_or_else(|| Thrown::reference_error(format!("{name} is not defined"))),
            Expr::Member { object, property } => {
                let object = self.eval_expr(object, env)?;
                let key = self.member_key(property, env)?;
                self.get_member(&object, &key)
            }
            other => Err(Thrown::type_error(format!(
                "invalid assignment target: {other:?}"
            ))),
        }
    }

    fn write_target(&mut self, target: &Expr, value: Value, env: &EnvRef) -> Result<(), Thrown> {
        match target {
            Expr::Identifier(name) => {
                if !Env::assign(env, name, value.clone()) {
                    // Sloppy-mode fallback: create a global binding.
                    Env::define(&self.globals, name, value);
                }
                Ok(())
            }
            Expr::Member { object, property } => {
                let object = self.eval_expr(object, env)?;
                let key = self.member_key(property, env)?;
                self.set_member(&object, &key, value)
            }
            other => Err(Thrown::type_error(format!(
                "invalid assignment target: {other:?}"
            ))),
        }
    }

    fn call(&mut self, callee: Value, this: Value, arguments: Vec<Value>) -> Result<Value, Thrown> {
        match callee {
            Value::Function(function) => {
                if self.depth >= self.max_depth {
                    return Err(Thrown::type_error("Maximum call stack size exceeded"));
                }
                self.depth += 1;
                let env = Env::new(Some(function.env.clone()));
                Env::define(&env, "this", this);
                for (index, parameter) in function.params.iter().enumerate() {
                    Env::define(
                        &env,
                        parameter,
                        arguments.get(index).cloned().unwrap_or(Value::Undefined),
                    );
                }
                if let Some(name) = &function.name {
                    Env::define(&env, name, Value::Function(function.clone()));
                }
                let result = self.exec_block(&function.body, &env);
                self.depth -= 1;
                match result? {
                    Flow::Return(value) => Ok(value),
                    _ => Ok(Value::Undefined),
                }
            }
            Value::Native(native) => (native.call)(self, arguments),
            other => Err(Thrown::type_error(format!(
                "{} is not a function",
                other.to_js_string()
            ))),
        }
    }

    /// Dispatches DOM methods for node handles. Returns `None` when `key` is
    /// not a DOM method so ordinary member lookup can continue.
    fn dom_method(
        &mut self,
        this: &Value,
        key: &str,
        arguments: &[Value],
    ) -> Result<Option<Value>, Thrown> {
        let Some((kind, node)) = dom::node_handle(this) else {
            return Ok(None);
        };

        if key == "dispatchEvent" {
            let event = dom::ensure_event(arguments.first().unwrap_or(&Value::Undefined));
            return Ok(Some(self.dispatch(node, event)?));
        }
        if key == "click" && kind == KIND_ELEMENT {
            return Ok(Some(self.dispatch(node, dom::make_event("click"))?));
        }

        match (kind.as_str(), key) {
            (KIND_DOCUMENT, "getElementById") => {
                let id = argument_string(arguments, 0);
                let Some(dom) = self.dom.as_ref() else {
                    return Ok(Some(Value::Null));
                };
                let found = dom.element_by_id(&id);
                Ok(Some(
                    found
                        .map(|node| dom.node_value(node))
                        .unwrap_or(Value::Null),
                ))
            }
            (KIND_DOCUMENT, "createElement") => {
                let tag = argument_string(arguments, 0);
                let Some(dom) = self.dom.as_mut() else {
                    return Ok(Some(Value::Null));
                };
                let node = dom.create_element(&tag);
                Ok(Some(dom.node_value(node)))
            }
            (KIND_DOCUMENT, "createTextNode") => {
                let text = argument_string(arguments, 0);
                let Some(dom) = self.dom.as_mut() else {
                    return Ok(Some(Value::Null));
                };
                let node = dom.create_text(&text);
                Ok(Some(dom.node_value(node)))
            }
            (KIND_DOCUMENT | KIND_ELEMENT, "querySelector") => {
                let selector = argument_string(arguments, 0);
                let Some(dom) = self.dom.as_ref() else {
                    return Ok(Some(Value::Null));
                };
                let found = dom.select(node, &selector).first().copied();
                Ok(Some(
                    found
                        .map(|node| dom.node_value(node))
                        .unwrap_or(Value::Null),
                ))
            }
            (KIND_DOCUMENT | KIND_ELEMENT, "querySelectorAll") => {
                let selector = argument_string(arguments, 0);
                let Some(dom) = self.dom.as_ref() else {
                    return Ok(Some(Value::Array(Rc::new(RefCell::new(Vec::new())))));
                };
                let items: Vec<Value> = dom
                    .select(node, &selector)
                    .into_iter()
                    .map(|node| dom.node_value(node))
                    .collect();
                Ok(Some(Value::Array(Rc::new(RefCell::new(items)))))
            }
            (KIND_DOCUMENT | KIND_ELEMENT, "appendChild") => {
                let Some(child_value) = arguments.first() else {
                    return Err(Thrown::type_error("appendChild requires a node"));
                };
                let Some((child_kind, child)) = dom::node_handle(child_value) else {
                    return Err(Thrown::type_error("appendChild expects a DOM node"));
                };
                if child_kind == KIND_DOCUMENT {
                    return Err(Thrown::type_error("cannot append a document node"));
                }
                let Some(dom) = self.dom.as_mut() else {
                    return Ok(Some(child_value.clone()));
                };
                if dom.is_ancestor(child, node) {
                    return Err(Thrown::type_error(
                        "cannot append a node to its own descendant",
                    ));
                }
                dom.append_child(node, child);
                Ok(Some(child_value.clone()))
            }
            (KIND_DOCUMENT | KIND_ELEMENT, "removeChild") => {
                let Some(child_value) = arguments.first() else {
                    return Err(Thrown::type_error("removeChild requires a node"));
                };
                let Some((_, child)) = dom::node_handle(child_value) else {
                    return Err(Thrown::type_error("removeChild expects a DOM node"));
                };
                let Some(dom) = self.dom.as_mut() else {
                    return Ok(Some(child_value.clone()));
                };
                if !dom.remove_child(node, child) {
                    return Err(Thrown::type_error("node is not a child of this element"));
                }
                Ok(Some(child_value.clone()))
            }
            (KIND_ELEMENT, "remove") => {
                if let Some(dom) = self.dom.as_mut() {
                    let parent = dom.document.borrow().parent(node);
                    if let Some(parent) = parent {
                        dom.remove_child(parent, node);
                    }
                }
                Ok(Some(Value::Undefined))
            }
            (KIND_ELEMENT, "setAttribute") => {
                let name = argument_string(arguments, 0);
                let value = argument_string(arguments, 1);
                if let Some(dom) = self.dom.as_mut() {
                    dom.set_attribute(node, &name, value);
                }
                Ok(Some(Value::Undefined))
            }
            (KIND_ELEMENT, "getAttribute") => {
                let name = argument_string(arguments, 0);
                let Some(dom) = self.dom.as_ref() else {
                    return Ok(Some(Value::Null));
                };
                let value = dom
                    .document
                    .borrow()
                    .attribute(node, &name)
                    .map(str::to_string);
                Ok(Some(value.map(Value::string).unwrap_or(Value::Null)))
            }
            (KIND_ELEMENT, "hasAttribute") => {
                let name = argument_string(arguments, 0);
                let Some(dom) = self.dom.as_ref() else {
                    return Ok(Some(Value::Boolean(false)));
                };
                let present = dom.document.borrow().attribute(node, &name).is_some();
                Ok(Some(Value::Boolean(present)))
            }
            (KIND_ELEMENT, "removeAttribute") => {
                let name = argument_string(arguments, 0);
                if let Some(dom) = self.dom.as_mut() {
                    dom.remove_attribute(node, &name);
                }
                Ok(Some(Value::Undefined))
            }
            (KIND_DOCUMENT | KIND_ELEMENT, "addEventListener") => {
                let event = argument_string(arguments, 0);
                let Some(callback) = arguments.get(1).cloned() else {
                    return Err(Thrown::type_error(
                        "addEventListener requires a listener function",
                    ));
                };
                if let Some(dom) = self.dom.as_mut() {
                    dom.add_listener(node, &event, callback);
                }
                Ok(Some(Value::Undefined))
            }
            (KIND_DOCUMENT | KIND_ELEMENT, "removeEventListener") => {
                let event = argument_string(arguments, 0);
                if let Some(callback) = arguments.get(1) {
                    if let Some(dom) = self.dom.as_mut() {
                        dom.remove_listener(node, &event, callback);
                    }
                }
                Ok(Some(Value::Undefined))
            }
            _ => Ok(None),
        }
    }

    /// Handles methods on DOM event objects.
    fn event_method(
        &mut self,
        this: &Value,
        key: &str,
        _arguments: &[Value],
    ) -> Result<Option<Value>, Thrown> {
        match key {
            "preventDefault" => {
                dom::set_object_property(this, "defaultPrevented", Value::Boolean(true));
                Ok(Some(Value::Undefined))
            }
            "stopPropagation" => {
                dom::set_object_property(this, "propagationStopped", Value::Boolean(true));
                Ok(Some(Value::Undefined))
            }
            _ => Ok(None),
        }
    }

    /// Dispatches `event` at `target`, bubbling up through ancestors, and
    /// returns whether the default action was not prevented.
    fn dispatch(&mut self, target: vhe_html::NodeId, event: Value) -> Result<Value, Thrown> {
        let type_name = dom::object_property(&event, "type")
            .map(|value| value.to_js_string())
            .unwrap_or_default();
        let target_value = match self.dom.as_ref() {
            Some(dom) => dom.node_value(target),
            None => Value::Undefined,
        };
        dom::set_object_property(&event, "target", target_value);

        let mut current = Some(target);
        while let Some(node) = current {
            let (listeners, this_value) = match self.dom.as_ref() {
                Some(dom) => (dom.listeners_for(node, &type_name), dom.node_value(node)),
                None => break,
            };
            dom::set_object_property(&event, "currentTarget", this_value.clone());
            for listener in listeners {
                self.call(listener, this_value.clone(), vec![event.clone()])?;
                if dom::event_flag(&event, "propagationStopped") {
                    break;
                }
            }
            if dom::event_flag(&event, "propagationStopped") {
                break;
            }
            current = match self.dom.as_ref() {
                Some(dom) => dom.document.borrow().parent(node),
                None => None,
            };
        }
        Ok(Value::Boolean(!dom::event_flag(&event, "defaultPrevented")))
    }
}

fn argument_string(arguments: &[Value], index: usize) -> String {
    arguments
        .get(index)
        .map(Value::to_js_string)
        .unwrap_or_default()
}

impl Default for Interpreter {
    fn default() -> Self {
        Self::new()
    }
}

fn compare(left: &Value, right: &Value, predicate: impl Fn(std::cmp::Ordering) -> bool) -> bool {
    if let (Value::String(left), Value::String(right)) = (left, right) {
        return predicate(left.as_ref().cmp(right.as_ref()));
    }
    let left = left.to_number();
    let right = right.to_number();
    if left.is_nan() || right.is_nan() {
        return false;
    }
    left.partial_cmp(&right).map(predicate).unwrap_or(false)
}

fn call_builtin_method(
    this: &Value,
    key: &str,
    arguments: &[Value],
) -> Result<Option<Value>, Thrown> {
    match this {
        Value::Array(items) => match key {
            "push" => {
                let mut items = items.borrow_mut();
                for argument in arguments {
                    items.push(argument.clone());
                }
                Ok(Some(Value::Number(items.len() as f64)))
            }
            "pop" => Ok(Some(items.borrow_mut().pop().unwrap_or(Value::Undefined))),
            "join" => {
                let separator = arguments
                    .first()
                    .map(Value::to_js_string)
                    .unwrap_or_else(|| ",".to_string());
                let items = items.borrow();
                let parts: Vec<String> = items
                    .iter()
                    .map(|item| match item {
                        Value::Undefined | Value::Null => String::new(),
                        other => other.to_js_string(),
                    })
                    .collect();
                Ok(Some(Value::string(parts.join(&separator))))
            }
            "indexOf" => {
                let needle = arguments.first().cloned().unwrap_or(Value::Undefined);
                let position = items
                    .borrow()
                    .iter()
                    .position(|item| item.strict_equals(&needle));
                Ok(Some(Value::Number(
                    position.map(|index| index as f64).unwrap_or(-1.0),
                )))
            }
            _ => Ok(None),
        },
        Value::String(text) => match key {
            "charAt" => {
                let index = arguments
                    .first()
                    .map(Value::to_number)
                    .unwrap_or(0.0)
                    .max(0.0) as usize;
                Ok(Some(Value::string(
                    text.chars()
                        .nth(index)
                        .map(|character| character.to_string())
                        .unwrap_or_default(),
                )))
            }
            "toUpperCase" => Ok(Some(Value::string(text.to_uppercase()))),
            "toLowerCase" => Ok(Some(Value::string(text.to_lowercase()))),
            "includes" => {
                let needle = arguments
                    .first()
                    .map(Value::to_js_string)
                    .unwrap_or_default();
                Ok(Some(Value::Boolean(text.contains(&needle))))
            }
            "trim" => Ok(Some(Value::string(text.trim().to_string()))),
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}

fn native_console_log(
    interpreter: &mut Interpreter,
    arguments: Vec<Value>,
) -> Result<Value, Thrown> {
    let line = arguments
        .iter()
        .map(Value::to_js_string)
        .collect::<Vec<_>>()
        .join(" ");
    interpreter.output.push_str(&line);
    interpreter.output.push('\n');
    Ok(Value::Undefined)
}

fn native_host_call(interpreter: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    let method = match arguments.first() {
        Some(Value::String(method)) => method.to_string(),
        _ => {
            return Err(Thrown::new(Value::String(Rc::from(
                "__vheHost requires a method name",
            ))));
        }
    };
    let params = arguments.get(1).cloned().unwrap_or(Value::Undefined);
    let Some(host) = interpreter.host.as_mut() else {
        return Err(Thrown::new(Value::String(Rc::from(
            "host API is not available",
        ))));
    };
    host(&method, &params).map_err(|message| Thrown::new(Value::String(Rc::from(message))))
}

fn native_math_abs(_: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    Ok(Value::Number(
        arguments
            .first()
            .map(Value::to_number)
            .unwrap_or(f64::NAN)
            .abs(),
    ))
}

fn native_math_floor(_: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    Ok(Value::Number(
        arguments
            .first()
            .map(Value::to_number)
            .unwrap_or(f64::NAN)
            .floor(),
    ))
}

fn native_math_ceil(_: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    Ok(Value::Number(
        arguments
            .first()
            .map(Value::to_number)
            .unwrap_or(f64::NAN)
            .ceil(),
    ))
}

fn native_math_round(_: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    let value = arguments.first().map(Value::to_number).unwrap_or(f64::NAN);
    if value.is_nan() || value.is_infinite() {
        return Ok(Value::Number(value));
    }
    Ok(Value::Number((value + 0.5).floor()))
}

fn native_math_max(_: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    let mut result = f64::NEG_INFINITY;
    for argument in &arguments {
        let value = argument.to_number();
        if value.is_nan() {
            return Ok(Value::Number(f64::NAN));
        }
        if value > result {
            result = value;
        }
    }
    Ok(Value::Number(result))
}

fn native_math_min(_: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    let mut result = f64::INFINITY;
    for argument in &arguments {
        let value = argument.to_number();
        if value.is_nan() {
            return Ok(Value::Number(f64::NAN));
        }
        if value < result {
            result = value;
        }
    }
    Ok(Value::Number(result))
}

fn native_parse_int(_: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    let text = arguments
        .first()
        .map(Value::to_js_string)
        .unwrap_or_default();
    let radix = arguments
        .get(1)
        .map(Value::to_number)
        .filter(|value| (2.0..=36.0).contains(value))
        .unwrap_or(10.0) as u32;
    let trimmed = text.trim_start();
    let (sign, digits) = match trimmed.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let mut end = 0;
    for (index, character) in digits.char_indices() {
        if character.is_digit(radix) {
            end = index + character.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 {
        return Ok(Value::Number(f64::NAN));
    }
    match i64::from_str_radix(&digits[..end], radix) {
        Ok(value) => Ok(Value::Number(sign * value as f64)),
        Err(_) => Ok(Value::Number(f64::NAN)),
    }
}

fn native_string(_: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    Ok(Value::string(
        arguments
            .first()
            .map(Value::to_js_string)
            .unwrap_or_default(),
    ))
}

fn native_number(_: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    Ok(Value::Number(
        arguments.first().map(Value::to_number).unwrap_or(0.0),
    ))
}

fn native_boolean(_: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    Ok(Value::Boolean(
        arguments.first().map(Value::is_truthy).unwrap_or(false),
    ))
}

fn native_is_nan(_: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    Ok(Value::Boolean(
        arguments
            .first()
            .map(|value| value.to_number().is_nan())
            .unwrap_or(true),
    ))
}

fn native_object_keys(_: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    let keys: Vec<Value> = match arguments.first() {
        Some(Value::Object(object)) => object
            .borrow()
            .props
            .keys()
            .map(|key| Value::string(key.clone()))
            .collect(),
        Some(Value::Array(items)) => (0..items.borrow().len())
            .map(|index| Value::string(index.to_string()))
            .collect(),
        _ => {
            return Err(Thrown::type_error("Object.keys expects an object or array"));
        }
    };
    Ok(Value::Array(Rc::new(std::cell::RefCell::new(keys))))
}

fn native_request_animation_frame(
    interpreter: &mut Interpreter,
    arguments: Vec<Value>,
) -> Result<Value, Thrown> {
    let Some(callback) = arguments.first().cloned() else {
        return Err(Thrown::type_error(
            "requestAnimationFrame requires a callback",
        ));
    };
    let Some(dom) = interpreter.dom.as_mut() else {
        return Ok(Value::Number(0.0));
    };
    Ok(Value::Number(dom.push_frame(callback)))
}

fn native_cancel_animation_frame(
    interpreter: &mut Interpreter,
    arguments: Vec<Value>,
) -> Result<Value, Thrown> {
    let id = arguments.first().map(Value::to_number).unwrap_or(f64::NAN);
    if let Some(dom) = interpreter.dom.as_mut() {
        dom.cancel_frame(id);
    }
    Ok(Value::Undefined)
}

fn install_globals(globals: &EnvRef) {
    Env::define(globals, "undefined", Value::Undefined);
    Env::define(globals, "NaN", Value::Number(f64::NAN));
    Env::define(globals, "Infinity", Value::Number(f64::INFINITY));
    Env::define(globals, "this", Value::Undefined);

    let console = Object::new();
    console.borrow_mut().props.insert(
        "log".to_string(),
        Value::Native(Rc::new(NativeFunction {
            name: "log",
            call: native_console_log,
        })),
    );
    Env::define(globals, "console", Value::Object(console));

    Env::define(
        globals,
        "__vheHost",
        Value::Native(Rc::new(NativeFunction {
            name: "__vheHost",
            call: native_host_call,
        })),
    );
    Env::define(
        globals,
        "__vheDefer",
        Value::Native(Rc::new(NativeFunction {
            name: "__vheDefer",
            call: native_defer,
        })),
    );

    let math = Object::new();
    {
        let mut math = math.borrow_mut();
        math.props
            .insert("PI".to_string(), Value::Number(std::f64::consts::PI));
        let functions: [(&str, crate::value::NativeFn); 7] = [
            ("abs", native_math_abs),
            ("floor", native_math_floor),
            ("ceil", native_math_ceil),
            ("round", native_math_round),
            ("max", native_math_max),
            ("min", native_math_min),
            ("sqrt", native_math_sqrt),
        ];
        for (name, call) in functions {
            math.props.insert(
                name.to_string(),
                Value::Native(Rc::new(NativeFunction { name, call })),
            );
        }
    }
    Env::define(globals, "Math", Value::Object(math));

    Env::define(
        globals,
        "String",
        Value::Native(Rc::new(NativeFunction {
            name: "String",
            call: native_string,
        })),
    );
    Env::define(
        globals,
        "Number",
        Value::Native(Rc::new(NativeFunction {
            name: "Number",
            call: native_number,
        })),
    );
    Env::define(
        globals,
        "Boolean",
        Value::Native(Rc::new(NativeFunction {
            name: "Boolean",
            call: native_boolean,
        })),
    );
    Env::define(
        globals,
        "parseInt",
        Value::Native(Rc::new(NativeFunction {
            name: "parseInt",
            call: native_parse_int,
        })),
    );
    Env::define(
        globals,
        "isNaN",
        Value::Native(Rc::new(NativeFunction {
            name: "isNaN",
            call: native_is_nan,
        })),
    );

    let object = Object::new();
    object.borrow_mut().props.insert(
        "keys".to_string(),
        Value::Native(Rc::new(NativeFunction {
            name: "keys",
            call: native_object_keys,
        })),
    );
    Env::define(globals, "Object", Value::Object(object));

    Env::define(
        globals,
        "requestAnimationFrame",
        Value::Native(Rc::new(NativeFunction {
            name: "requestAnimationFrame",
            call: native_request_animation_frame,
        })),
    );
    Env::define(
        globals,
        "cancelAnimationFrame",
        Value::Native(Rc::new(NativeFunction {
            name: "cancelAnimationFrame",
            call: native_cancel_animation_frame,
        })),
    );
}

fn native_defer(interpreter: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    let callback = arguments.first().cloned().unwrap_or(Value::Undefined);
    if !matches!(callback, Value::Function(_) | Value::Native(_)) {
        return Err(Thrown::type_error("__vheDefer expects a function"));
    }
    interpreter.enqueue_microtask(callback);
    Ok(Value::Undefined)
}

fn native_math_sqrt(_: &mut Interpreter, arguments: Vec<Value>) -> Result<Value, Thrown> {
    Ok(Value::Number(
        arguments
            .first()
            .map(Value::to_number)
            .unwrap_or(f64::NAN)
            .sqrt(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(source: &str) -> Value {
        Interpreter::new()
            .run(source)
            .unwrap_or_else(|error| panic!("{source} failed: {error}"))
    }

    fn eval_string(source: &str) -> String {
        eval(source).to_js_string()
    }

    fn expect_error(source: &str, needle: &str) {
        let error = Interpreter::new().run(source).unwrap_err();
        assert!(
            error.message.contains(needle),
            "error `{}` did not contain `{needle}`",
            error.message
        );
    }

    #[test]
    fn evaluates_arithmetic_with_precedence() {
        assert_eq!(eval_string("1 + 2 * 3"), "7");
        assert_eq!(eval_string("(1 + 2) * 3"), "9");
        assert_eq!(eval_string("7 % 4"), "3");
        assert_eq!(eval_string("1 / 0"), "Infinity");
    }

    #[test]
    fn concatenates_strings_and_coerces() {
        assert_eq!(eval_string("'a' + 1 + true"), "a1true");
        assert_eq!(eval_string("1 + 2 + '3'"), "33");
        assert_eq!(eval_string("'x' === \"x\""), "true");
        assert_eq!(eval_string("1 == '1'"), "true");
        assert_eq!(eval_string("1 === '1'"), "false");
    }

    #[test]
    fn variables_functions_and_recursion() {
        let source = "
            function factorial(n) {
                if (n <= 1) return 1;
                return n * factorial(n - 1);
            }
            factorial(5);
        ";
        assert_eq!(eval_string(source), "120");
    }

    #[test]
    fn closures_capture_their_environment() {
        let source = "
            function makeCounter() {
                let count = 0;
                return function () { count += 1; return count; };
            }
            const counter = makeCounter();
            counter();
            counter();
        ";
        assert_eq!(eval_string(source), "2");
    }

    #[test]
    fn loops_support_break_and_continue() {
        let source = "
            let total = 0;
            for (let i = 0; i < 10; i++) {
                if (i === 5) continue;
                if (i === 8) break;
                total += i;
            }
            total;
        ";
        assert_eq!(eval_string(source), "23");
    }

    #[test]
    fn while_loop_runs() {
        let source = "
            let n = 0;
            while (n < 4) { n += 1; }
            n;
        ";
        assert_eq!(eval_string(source), "4");
    }

    #[test]
    fn arrays_support_indexing_length_and_methods() {
        let source = "
            const list = [];
            list.push('a');
            list.push('b');
            list.push(3);
            list[1] = 'B';
            list.length + ':' + list.join('-') + ':' + list.indexOf('z');
        ";
        assert_eq!(eval_string(source), "3:a-B-3:-1");
        assert_eq!(eval_string("const a = [1, 2]; a.pop(); a.length;"), "1");
    }

    #[test]
    fn objects_store_and_read_properties() {
        let source = "
            const point = { x: 1, y: 2 };
            point.x += 4;
            const keys = Object.keys(point);
            keys.length + ':' + point.x + ':' + point['y'];
        ";
        assert_eq!(eval_string(source), "2:5:2");
    }

    #[test]
    fn throw_is_caught_and_finally_always_runs() {
        let source = "
            let log = '';
            try { throw 'boom'; }
            catch (error) { log += error; }
            finally { log += '!'; }
            log;
        ";
        assert_eq!(eval_string(source), "boom!");
    }

    #[test]
    fn finally_runs_on_return() {
        let source = "
            let log = '';
            function f() {
                try { return 'value'; }
                finally { log = 'finally'; }
            }
            f() + ':' + log;
        ";
        assert_eq!(eval_string(source), "value:finally");
    }

    #[test]
    fn typeof_and_logical_operators() {
        assert_eq!(eval_string("typeof 1"), "number");
        assert_eq!(eval_string("typeof 'a'"), "string");
        assert_eq!(eval_string("typeof missing"), "undefined");
        assert_eq!(eval_string("typeof null"), "object");
        assert_eq!(eval_string("0 && 'x'"), "0");
        assert_eq!(eval_string("'' || 'fallback'"), "fallback");
        assert_eq!(eval_string("!true"), "false");
    }

    #[test]
    fn update_operators_return_expected_values() {
        let source = "
            let x = 1;
            const a = x++;
            const b = ++x;
            a + ':' + b + ':' + x;
        ";
        assert_eq!(eval_string(source), "1:3:3");
    }

    #[test]
    fn console_log_captures_output() {
        let mut interpreter = Interpreter::new();
        interpreter.run("console.log('hello', 1 + 1);").unwrap();
        assert_eq!(interpreter.output, "hello 2\n");
    }

    #[test]
    fn builtins_convert_values() {
        assert_eq!(eval_string("String(42)"), "42");
        assert_eq!(eval_string("Number('3.5')"), "3.5");
        assert_eq!(eval_string("Boolean(0)"), "false");
        assert_eq!(eval_string("parseInt('42px')"), "42");
        assert_eq!(eval_string("parseInt('ff', 16)"), "255");
        assert_eq!(eval_string("Math.max(1, 5, 3)"), "5");
        assert_eq!(eval_string("Math.round(-1.5)"), "-1");
        assert_eq!(eval_string("isNaN(parseInt('abc'))"), "true");
    }

    #[test]
    fn reports_runtime_errors() {
        expect_error("missingVariable;", "is not defined");
        expect_error("null.x;", "Cannot read properties of null");
        expect_error("const x = 1; x();", "is not a function");
        expect_error("throw 'failure';", "failure");
    }

    #[test]
    fn reports_stack_overflow() {
        expect_error(
            "function f() { return f(); } f();",
            "Maximum call stack size exceeded",
        );
    }
}
