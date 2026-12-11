//! Runtime values, objects, environments and JavaScript coercion helpers.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use crate::ast::Stmt;
use crate::interpreter::Interpreter;

pub type EnvRef = Rc<RefCell<Env>>;

/// Lexical environment: a variable map plus an optional parent scope.
#[derive(Debug)]
pub struct Env {
    pub vars: BTreeMap<String, Value>,
    pub parent: Option<EnvRef>,
}

impl Env {
    pub fn new(parent: Option<EnvRef>) -> EnvRef {
        Rc::new(RefCell::new(Self {
            vars: BTreeMap::new(),
            parent,
        }))
    }

    /// Looks a name up the scope chain.
    pub fn get(env: &EnvRef, name: &str) -> Option<Value> {
        let borrowed = env.borrow();
        if let Some(value) = borrowed.vars.get(name) {
            return Some(value.clone());
        }
        let parent = borrowed.parent.clone();
        drop(borrowed);
        parent.and_then(|parent| Env::get(&parent, name))
    }

    /// Updates an existing binding; returns false when the name is unknown.
    pub fn assign(env: &EnvRef, name: &str, value: Value) -> bool {
        {
            let mut borrowed = env.borrow_mut();
            if let Some(slot) = borrowed.vars.get_mut(name) {
                *slot = value;
                return true;
            }
        }
        let parent = env.borrow().parent.clone();
        match parent {
            Some(parent) => Env::assign(&parent, name, value),
            None => false,
        }
    }

    /// Defines (or overwrites) a binding in this scope only.
    pub fn define(env: &EnvRef, name: &str, value: Value) {
        env.borrow_mut().vars.insert(name.to_string(), value);
    }
}

/// A user-defined function value.
pub struct Function {
    pub name: Option<String>,
    pub params: Vec<String>,
    pub body: Rc<Vec<Stmt>>,
    pub env: EnvRef,
}

impl fmt::Debug for Function {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Function")
            .field("name", &self.name)
            .field("params", &self.params)
            .finish_non_exhaustive()
    }
}

/// Signature of a native (Rust-implemented) built-in function.
pub type NativeFn = fn(&mut Interpreter, Vec<Value>) -> Result<Value, Thrown>;

/// A built-in function implemented in Rust.
pub struct NativeFunction {
    pub name: &'static str,
    pub call: NativeFn,
}

impl fmt::Debug for NativeFunction {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "NativeFunction({})", self.name)
    }
}

/// A plain object with string-keyed properties.
#[derive(Clone, Debug, Default)]
pub struct Object {
    pub props: BTreeMap<String, Value>,
}

impl Object {
    pub fn new() -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self::default()))
    }
}

#[derive(Clone)]
pub enum Value {
    Undefined,
    Null,
    Boolean(bool),
    Number(f64),
    String(Rc<str>),
    Array(Rc<RefCell<Vec<Value>>>),
    Object(Rc<RefCell<Object>>),
    Function(Rc<Function>),
    Native(Rc<NativeFunction>),
}

impl fmt::Debug for Value {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Undefined => write!(formatter, "undefined"),
            Value::Null => write!(formatter, "null"),
            Value::Boolean(value) => write!(formatter, "{value}"),
            Value::Number(value) => write!(formatter, "{value}"),
            Value::String(value) => write!(formatter, "\"{value}\""),
            Value::Array(items) => write!(formatter, "Array({})", items.borrow().len()),
            Value::Object(object) => write!(formatter, "Object({})", object.borrow().props.len()),
            Value::Function(function) => {
                write!(
                    formatter,
                    "Function({})",
                    function.name.as_deref().unwrap_or("")
                )
            }
            Value::Native(native) => write!(formatter, "NativeFunction({})", native.name),
        }
    }
}

/// A thrown JavaScript value together with a message for diagnostics.
#[derive(Clone, Debug)]
pub struct Thrown {
    pub value: Value,
    pub message: String,
}

impl Thrown {
    pub fn new(value: Value) -> Self {
        let message = value.to_js_string();
        Self { value, message }
    }

    pub fn type_error(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            value: Value::String(Rc::from(message.clone())),
            message,
        }
    }

    pub fn reference_error(message: impl Into<String>) -> Self {
        Self::type_error(message)
    }
}

impl fmt::Display for Thrown {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.message)
    }
}

impl Value {
    pub fn string(text: impl Into<String>) -> Self {
        Value::String(Rc::from(text.into()))
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Undefined => "undefined",
            Value::Null => "object",
            Value::Boolean(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "object",
            Value::Object(_) => "object",
            Value::Function(_) | Value::Native(_) => "function",
        }
    }

    pub fn is_truthy(&self) -> bool {
        match self {
            Value::Undefined | Value::Null => false,
            Value::Boolean(value) => *value,
            Value::Number(value) => *value != 0.0 && !value.is_nan(),
            Value::String(value) => !value.is_empty(),
            _ => true,
        }
    }

    /// JavaScript `String(value)` (used for display and `+` concatenation).
    pub fn to_js_string(&self) -> String {
        match self {
            Value::Undefined => "undefined".to_string(),
            Value::Null => "null".to_string(),
            Value::Boolean(value) => value.to_string(),
            Value::Number(value) => number_to_string(*value),
            Value::String(value) => value.to_string(),
            Value::Array(items) => {
                let items = items.borrow();
                let mut parts = Vec::with_capacity(items.len());
                for item in items.iter() {
                    match item {
                        Value::Undefined | Value::Null => parts.push(String::new()),
                        other => parts.push(other.to_js_string()),
                    }
                }
                parts.join(",")
            }
            Value::Object(_) => "[object Object]".to_string(),
            Value::Function(function) => {
                format!(
                    "function {}() {{ [interpreted code] }}",
                    function.name.as_deref().unwrap_or("")
                )
            }
            Value::Native(native) => {
                format!("function {}() {{ [native code] }}", native.name)
            }
        }
    }

    /// JavaScript `Number(value)` coercion.
    pub fn to_number(&self) -> f64 {
        match self {
            Value::Undefined => f64::NAN,
            Value::Null => 0.0,
            Value::Boolean(value) => {
                if *value {
                    1.0
                } else {
                    0.0
                }
            }
            Value::Number(value) => *value,
            Value::String(value) => string_to_number(value),
            Value::Array(_) => string_to_number(&self.to_js_string()),
            Value::Object(_) => f64::NAN,
            Value::Function(_) | Value::Native(_) => f64::NAN,
        }
    }

    pub fn strict_equals(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Undefined, Value::Undefined) | (Value::Null, Value::Null) => true,
            (Value::Boolean(left), Value::Boolean(right)) => left == right,
            (Value::Number(left), Value::Number(right)) => left == right,
            (Value::String(left), Value::String(right)) => left == right,
            (Value::Array(left), Value::Array(right)) => Rc::ptr_eq(left, right),
            (Value::Object(left), Value::Object(right)) => Rc::ptr_eq(left, right),
            (Value::Function(left), Value::Function(right)) => Rc::ptr_eq(left, right),
            (Value::Native(left), Value::Native(right)) => Rc::ptr_eq(left, right),
            _ => false,
        }
    }

    pub fn loose_equals(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Undefined | Value::Null, Value::Undefined | Value::Null) => true,
            (Value::Number(left), Value::Number(right)) => left == right,
            (Value::String(left), Value::String(right)) => left == right,
            (Value::Boolean(left), Value::Boolean(right)) => left == right,
            (Value::Number(left), Value::String(right)) => *left == string_to_number(right),
            (Value::String(left), Value::Number(right)) => string_to_number(left) == *right,
            (Value::Boolean(value), other) | (other, Value::Boolean(value)) => {
                Value::Number(if *value { 1.0 } else { 0.0 }).loose_equals(other)
            }
            (left, right) if left.is_object() && right.is_object() => left.strict_equals(right),
            _ => false,
        }
    }

    fn is_object(&self) -> bool {
        matches!(
            self,
            Value::Array(_) | Value::Object(_) | Value::Function(_) | Value::Native(_)
        )
    }
}

/// Formats a number the way JavaScript's default `String(n)` does for the
/// values this engine produces.
pub fn number_to_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 {
            "Infinity".to_string()
        } else {
            "-Infinity".to_string()
        };
    }
    if value == 0.0 {
        return "0".to_string();
    }
    value.to_string()
}

/// JavaScript `Number(string)` coercion for the supported literal forms.
pub fn string_to_number(text: &str) -> f64 {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return 0.0;
    }
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        return u64::from_str_radix(hex, 16)
            .map(|value| value as f64)
            .unwrap_or(f64::NAN);
    }
    match trimmed {
        "Infinity" | "+Infinity" => f64::INFINITY,
        "-Infinity" => f64::NEG_INFINITY,
        _ => trimmed.parse::<f64>().unwrap_or(f64::NAN),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coerces_numbers_to_strings() {
        assert_eq!(number_to_string(1.0), "1");
        assert_eq!(number_to_string(1.5), "1.5");
        assert_eq!(number_to_string(-0.0), "0");
        assert_eq!(number_to_string(f64::NAN), "NaN");
        assert_eq!(number_to_string(f64::INFINITY), "Infinity");
    }

    #[test]
    fn coerces_strings_to_numbers() {
        assert_eq!(string_to_number(""), 0.0);
        assert_eq!(string_to_number("  42 "), 42.0);
        assert_eq!(string_to_number("0x10"), 16.0);
        assert!(string_to_number("nope").is_nan());
        assert_eq!(string_to_number("Infinity"), f64::INFINITY);
    }

    #[test]
    fn loose_and_strict_equality_differ() {
        let one = Value::Number(1.0);
        let text = Value::string("1");
        assert!(one.loose_equals(&text));
        assert!(!one.strict_equals(&text));
        assert!(Value::Null.loose_equals(&Value::Undefined));
        assert!(!Value::Null.strict_equals(&Value::Undefined));
        assert!(Value::Boolean(true).loose_equals(&one));
    }

    #[test]
    fn arrays_and_objects_compare_by_identity() {
        let left = Value::Array(Rc::new(RefCell::new(vec![Value::Number(1.0)])));
        let right = left.clone();
        assert!(left.strict_equals(&right));
        let other = Value::Array(Rc::new(RefCell::new(Vec::new())));
        assert!(!left.strict_equals(&other));
    }
}
