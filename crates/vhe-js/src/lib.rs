//! Vantheor Web Engine JavaScript engine (Phase 3).
//!
//! A self-contained ECMAScript subset implemented from scratch: a hand-written
//! lexer, a recursive-descent parser producing a small AST, and a tree-walking
//! interpreter. No third-party JavaScript engine is used.
//!
//! Supported today: variables, arithmetic/logic/comparison operators,
//! assignment, `if`/`while`/`for`, functions with closures and recursion,
//! `break`/`continue`/`return`, `throw` and `try`/`catch`/`finally`,
//! array and object literals, member/call expressions, plus a small standard
//! library (`console.log`, `Math`, string/array/object helpers).
//!
//! Not implemented yet: prototype chains, `class`, arrow functions, template
//! literals, destructuring, spread, getters/setters, regular expressions,
//! `new`, generators/async, and the full Test262 conformance surface.

pub mod ast;
mod dom;
pub mod interpreter;
pub mod lexer;
pub mod parser;
pub mod value;

pub use interpreter::{HostCallback, Interpreter, JsError};
pub use lexer::{LexError, Token, TokenKind, tokenize};
pub use parser::{ParseError, parse};
pub use value::{
    Env, EnvRef, Function, NativeFunction, Object, Thrown, Value, number_to_string,
    string_to_number,
};

use std::cell::RefCell;
use std::rc::Rc;

use vhe_html::Document;

/// Stateful facade keeping one global environment and captured console output.
pub struct Engine {
    interpreter: Interpreter,
}

impl Engine {
    /// Creates an engine with the built-in globals installed.
    pub fn new() -> Self {
        let interpreter = Interpreter::new();
        let mut engine = Self { interpreter };
        engine
            .eval(PROMISE_SHIM)
            .expect("the bundled Promise shim must parse");
        engine
    }

    /// Creates an engine whose global `document` is backed by `document`.
    pub fn with_document(document: Rc<RefCell<Document>>) -> Self {
        let mut engine = Self {
            interpreter: Interpreter::with_document(document),
        };
        engine
            .eval(PROMISE_SHIM)
            .expect("the bundled Promise shim must parse");
        engine
    }

    /// Binds (or rebinds) the global `document` to a shared arena.
    pub fn attach_document(&mut self, document: Rc<RefCell<Document>>) {
        self.interpreter.attach_document(document);
    }

    /// The DOM arena backing `document`, when one is attached.
    pub fn document(&self) -> Option<Rc<RefCell<Document>>> {
        self.interpreter.document()
    }

    /// Installs the host callback used by `__vheHost`.
    pub fn set_host(&mut self, host: HostCallback) {
        self.interpreter.set_host(host);
    }

    /// Evaluates `source` in the engine's global environment and drains the
    /// microtask queue (Promise callbacks) before returning.
    pub fn eval(&mut self, source: &str) -> Result<Value, JsError> {
        let value = self.interpreter.run(source)?;
        self.interpreter.run_microtasks()?;
        Ok(value)
    }

    /// Drains queued Promise microtasks. Hosts call this after delivering
    /// events that may resolve promises outside of `eval`.
    pub fn run_microtasks(&mut self) -> Result<usize, JsError> {
        self.interpreter.run_microtasks()
    }

    /// Sets the per-evaluation statement budget. `0` disables the limit.
    pub fn set_max_steps(&mut self, max_steps: u64) {
        self.interpreter.set_max_steps(max_steps);
    }

    /// Statements executed in the most recent evaluation.
    pub fn steps(&self) -> u64 {
        self.interpreter.steps()
    }

    /// Captured `console.log` output so far.
    pub fn output(&self) -> &str {
        &self.interpreter.output
    }

    /// Takes and clears the captured `console.log` output.
    pub fn take_output(&mut self) -> String {
        std::mem::take(&mut self.interpreter.output)
    }

    /// Reports whether DOM mutations happened since the last call.
    pub fn take_dirty(&mut self) -> bool {
        self.interpreter.take_dirty()
    }

    /// Runs queued animation-frame callbacks once.
    pub fn run_animation_frames(&mut self) -> Result<usize, JsError> {
        self.interpreter.flush_animation_frames()
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

/// Minimal Promise implementation evaluated in every engine at construction.
///
/// Jobs are queued through the private `__vheDefer` primitive and drained by
/// `Engine::eval` / `Engine::run_microtasks`. `Promise` is callable directly
/// (`Promise(executor)`) because the parser does not implement `new` yet.
const PROMISE_SHIM: &str = r#"
var __vhePromiseSchedule = function (promise) {
  if (promise._state === 0 || promise._scheduled === true) { return; }
  promise._scheduled = true;
  __vheDefer(function () { __vhePromiseFlush(promise); });
};

var __vhePromiseFlush = function (promise) {
  promise._scheduled = false;
  if (promise._state === 0) { return; }
  var handlers = promise._handlers;
  promise._handlers = [];
  for (var i = 0; i < handlers.length; i = i + 1) {
    var handler = handlers[i];
    if (promise._state === 1) {
      if (typeof handler.ok !== 'function') {
        __vhePromiseResolve(handler.next, promise._value);
      } else {
        try { __vhePromiseResolve(handler.next, handler.ok(promise._value)); }
        catch (error) { __vhePromiseReject(handler.next, error); }
      }
    } else {
      if (typeof handler.fail !== 'function') {
        __vhePromiseReject(handler.next, promise._value);
      } else {
        try { __vhePromiseResolve(handler.next, handler.fail(promise._value)); }
        catch (error) { __vhePromiseReject(handler.next, error); }
      }
    }
  }
};

var __vhePromiseSettle = function (promise, state, value) {
  if (promise._state !== 0) { return; }
  promise._state = state;
  promise._value = value;
  __vhePromiseSchedule(promise);
};

var __vhePromiseResolve = function (promise, value) {
  if (value !== null && typeof value === 'object' && typeof value.then === 'function') {
    value.then(
      function (inner) { __vhePromiseSettle(promise, 1, inner); },
      function (reason) { __vhePromiseSettle(promise, 2, reason); }
    );
  } else {
    __vhePromiseSettle(promise, 1, value);
  }
};

var __vhePromiseReject = function (promise, reason) {
  __vhePromiseSettle(promise, 2, reason);
};

var __vheNewPromise = function () {
  var promise = { _state: 0, _value: undefined, _handlers: [], _scheduled: false };
  promise.then = function (onFulfilled, onRejected) {
    var next = __vheNewPromise();
    promise._handlers.push({ next: next, ok: onFulfilled, fail: onRejected });
    __vhePromiseSchedule(promise);
    return next;
  };
  promise["catch"] = function (onRejected) {
    return promise.then(undefined, onRejected);
  };
  promise["finally"] = function (onFinally) {
    return promise.then(
      function (value) {
        if (typeof onFinally === 'function') { onFinally(); }
        return value;
      },
      function (reason) {
        if (typeof onFinally === 'function') { onFinally(); }
        throw reason;
      }
    );
  };
  return promise;
};

var Promise = function (executor) {
  var promise = __vheNewPromise();
  var resolve = function (value) { __vhePromiseResolve(promise, value); };
  var reject = function (reason) { __vhePromiseReject(promise, reason); };
  try { executor(resolve, reject); }
  catch (error) { reject(error); }
  return promise;
};
"#;

#[cfg(test)]
mod tests {
    use super::Engine;

    #[test]
    fn engine_shares_globals_across_evaluations() {
        let mut engine = Engine::new();
        engine.eval("var counter = 1;").unwrap();
        let value = engine.eval("counter + 41").unwrap();
        assert_eq!(value.to_js_string(), "42");
    }

    #[test]
    fn engine_reports_console_output() {
        let mut engine = Engine::new();
        engine.eval("console.log('phase', 3);").unwrap();
        assert_eq!(engine.output(), "phase 3\n");
        assert_eq!(engine.take_output(), "phase 3\n");
        assert_eq!(engine.output(), "");
    }

    #[test]
    fn engine_surfaces_parse_errors() {
        let mut engine = Engine::new();
        let error = engine.eval("function (").unwrap_err();
        assert!(error.message.contains("expected"));
    }

    #[test]
    fn execution_budget_stops_runaway_loops() {
        let mut engine = Engine::new();
        engine.set_max_steps(5_000);
        let error = engine.eval("while (true) {}").unwrap_err();
        assert!(error.message.contains("execution budget"));
        assert!(engine.steps() > 5_000);
    }

    #[test]
    fn execution_budget_resets_between_evaluations() {
        let mut engine = Engine::new();
        engine.set_max_steps(5_000);
        for _ in 0..3 {
            let value = engine.eval(
                "var total = 0; for (var i = 0; i < 10; i = i + 1) { total = total + 1; } total;",
            );
            assert_eq!(value.unwrap().to_js_string(), "10");
        }
    }

    #[test]
    fn microtasks_run_after_the_program() {
        let mut engine = Engine::new();
        engine
            .eval("var seen = 'no'; __vheDefer(function () { seen = 'yes'; });")
            .unwrap();
        assert_eq!(engine.eval("seen").unwrap().to_js_string(), "yes");
    }

    #[test]
    fn promises_resolve_and_chain_like_microtasks() {
        let mut engine = Engine::new();
        engine
            .eval(
                "var log = ''; var p = Promise(function (resolve) { resolve(7); }); \
                 p.then(function (value) { log = log + 'v' + value; return value + 1; }) \
                  .then(function (value) { log = log + '-w' + value; });",
            )
            .unwrap();
        assert_eq!(engine.eval("log").unwrap().to_js_string(), "v7-w8");
    }

    #[test]
    fn promise_rejection_runs_catch_handlers() {
        let mut engine = Engine::new();
        engine
            .eval(
                "var seen = ''; var p = Promise(function (resolve, reject) { reject('bad'); }); \
                 p['catch'](function (reason) { seen = reason; });",
            )
            .unwrap();
        assert_eq!(engine.eval("seen").unwrap().to_js_string(), "bad");
    }
}
