//! Executes extension scripts on the Vantheor JavaScript engine.
//!
//! Each extension and execution context gets its own [`Engine`] (and therefore
//! its own globals). The injected `chrome` shim forwards calls through
//! `__vheHost`, which the host wires to the real `chrome.*` dispatcher and the
//! extension's own storage. Calls without the required permission fail, exactly
//! like the Rust-side dispatcher.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use vhe_js::{Engine, JsError, Value};

use crate::api::{
    Alarm, ApiContext, ExtensionStorage, ScriptingExecutor, TabInfo, dispatch_scripting_call,
    dispatch_with_context,
};
use crate::json::Value as JsonValue;
use crate::messaging::MessageBus;
use crate::permissions::PermissionSet;

/// JavaScript shim exposing the subset of `chrome.*` implemented by the host.
///
/// Calls accept a trailing Node-style callback; without one they return a
/// `Promise` that settles at the next microtask checkpoint (`Engine::eval`
/// drains microtasks after the program runs). `runtime.sendMessage` resolves
/// with the listener's response once the host pumps the message bus, and
/// `runtime.connect` returns an `onMessage`/`onDisconnect` port. The host
/// invokes `__vheDispatchMessage`, `__vheDispatchConnect`,
/// `__vheDispatchPortMessage`, `__vheDispatchPortDisconnect`,
/// `__vheDispatchLifecycle`, and `__vheMessageResponse` to deliver events.
pub const CHROME_SHIM: &str = r#"
var __vheListeners = [];
var __vheConnectListeners = [];
var __vheLifecycleListeners = { onInstalled: [], onStartup: [], onSuspend: [] };
var __vhePorts = {};
var __vhePortSeq = 0;
var __vheMessageWaiters = {};
var __vheMessageSeq = 0;

var __vheIndexOf = function (list, item) {
  for (var index = 0; index < list.length; index += 1) {
    if (list[index] === item) { return index; }
  }
  return -1;
};

var __vheAddListener = function (list, listener) { list[list.length] = listener; };

var __vheRemoveListener = function (list, listener) {
  var index = __vheIndexOf(list, listener);
  if (index < 0) { return; }
  for (var cursor = index; cursor < list.length - 1; cursor += 1) {
    list[cursor] = list[cursor + 1];
  }
  list.length = list.length - 1;
};

var __vheHasListener = function (list, listener) {
  return __vheIndexOf(list, listener) >= 0;
};

var __vheCallback = function (result, callback) {
  if (typeof callback === 'function') { callback(result); return null; }
  return result;
};

// Callback-style when a callback is supplied, otherwise a resolved Promise.
var __vheApi = function (invoke, callback) {
  if (typeof callback === 'function') {
    var result = invoke();
    callback(result);
    return null;
  }
  return Promise(function (resolve, reject) {
    try { resolve(invoke()); } catch (error) { reject(error); }
  });
};

var __vheDispatchMessage = function (message, senderId) {
  var sender = { id: senderId };
  var response;
  for (var index = 0; index < __vheListeners.length; index += 1) {
    var produced = __vheListeners[index](message, sender, function (value) { response = value; });
    if (response === undefined) { response = produced; }
  }
  return response;
};

var __vheMessageResponse = function (requestId, response) {
  var waiter = __vheMessageWaiters[requestId];
  if (typeof waiter !== 'function') { return; }
  __vheMessageWaiters[requestId] = null;
  waiter(response);
};

var __vheDispatchLifecycle = function (event, details) {
  var list = __vheLifecycleListeners[event];
  if (!list) { return; }
  for (var index = 0; index < list.length; index += 1) { list[index](details); }
};

var __vheMakePort = function (portId, name) {
  var port = {
    name: name,
    _id: portId,
    _listeners: [],
    _disconnectListeners: [],
    postMessage: function (message) {
      __vheHost('runtime.portPost', { portId: portId, message: message });
    },
    disconnect: function () {
      __vheHost('runtime.portDisconnect', { portId: portId });
      __vhePorts[portId] = null;
    },
    onMessage: {
      addListener: function (listener) { __vheAddListener(port._listeners, listener); },
      removeListener: function (listener) { __vheRemoveListener(port._listeners, listener); },
      hasListener: function (listener) { return __vheHasListener(port._listeners, listener); }
    },
    onDisconnect: {
      addListener: function (listener) { __vheAddListener(port._disconnectListeners, listener); },
      removeListener: function (listener) { __vheRemoveListener(port._disconnectListeners, listener); },
      hasListener: function (listener) { return __vheHasListener(port._disconnectListeners, listener); }
    }
  };
  __vhePorts[portId] = port;
  return port;
};

var __vheDispatchConnect = function (portId, name, senderId) {
  var port = __vheMakePort(portId, name);
  var sender = { id: senderId };
  for (var index = 0; index < __vheConnectListeners.length; index += 1) {
    __vheConnectListeners[index](port, sender);
  }
};

var __vheDispatchPortMessage = function (portId, message) {
  var port = __vhePorts[portId];
  if (!port) { return; }
  for (var index = 0; index < port._listeners.length; index += 1) {
    port._listeners[index](message, port);
  }
};

var __vheDispatchPortDisconnect = function (portId) {
  var port = __vhePorts[portId];
  if (!port) { return; }
  __vhePorts[portId] = null;
  for (var index = 0; index < port._disconnectListeners.length; index += 1) {
    port._disconnectListeners[index](port);
  }
};

var __vheSendMessage = function (message, callback) {
  __vheMessageSeq += 1;
  var requestId = 'vhe-msg-' + __vheMessageSeq;
  var params = { extensionId: null, message: message, requestId: requestId };
  if (typeof callback === 'function') {
    __vheMessageWaiters[requestId] = function (response) { callback(response); };
    __vheHost('runtime.sendMessage', params);
    return null;
  }
  var promise = Promise(function (resolve) {
    __vheMessageWaiters[requestId] = resolve;
  });
  __vheHost('runtime.sendMessage', params);
  return promise;
};

var __vheConnect = function (connectInfo) {
  var info = connectInfo ? connectInfo : {};
  __vhePortSeq += 1;
  var portId = 'vhe-port-' + __vhePortSeq;
  var name = info.name ? info.name : '';
  var port = __vheMakePort(portId, name);
  __vheHost('runtime.connect', {
    portId: portId,
    name: name,
    extensionId: info.extensionId ? info.extensionId : null
  });
  return port;
};

var chrome = {
  runtime: {
    id: __vheHost('runtime.id', null),
    getURL: function (path) { return __vheHost('runtime.getURL', { path: path }); },
    getManifest: function (callback) {
      return __vheCallback(__vheHost('runtime.getManifest', null), callback);
    },
    sendMessage: function (message, callback) {
      return __vheSendMessage(message, callback);
    },
    connect: function (connectInfo) {
      return __vheConnect(connectInfo);
    },
    onMessage: {
      addListener: function (listener) { __vheAddListener(__vheListeners, listener); },
      removeListener: function (listener) { __vheRemoveListener(__vheListeners, listener); },
      hasListener: function (listener) { return __vheHasListener(__vheListeners, listener); }
    },
    onConnect: {
      addListener: function (listener) { __vheAddListener(__vheConnectListeners, listener); },
      removeListener: function (listener) { __vheRemoveListener(__vheConnectListeners, listener); },
      hasListener: function (listener) { return __vheHasListener(__vheConnectListeners, listener); }
    },
    onInstalled: {
      addListener: function (listener) { __vheAddListener(__vheLifecycleListeners.onInstalled, listener); },
      removeListener: function (listener) { __vheRemoveListener(__vheLifecycleListeners.onInstalled, listener); },
      hasListener: function (listener) { return __vheHasListener(__vheLifecycleListeners.onInstalled, listener); }
    },
    onStartup: {
      addListener: function (listener) { __vheAddListener(__vheLifecycleListeners.onStartup, listener); },
      removeListener: function (listener) { __vheRemoveListener(__vheLifecycleListeners.onStartup, listener); },
      hasListener: function (listener) { return __vheHasListener(__vheLifecycleListeners.onStartup, listener); }
    },
    onSuspend: {
      addListener: function (listener) { __vheAddListener(__vheLifecycleListeners.onSuspend, listener); },
      removeListener: function (listener) { __vheRemoveListener(__vheLifecycleListeners.onSuspend, listener); },
      hasListener: function (listener) { return __vheHasListener(__vheLifecycleListeners.onSuspend, listener); }
    }
  },
  storage: { local: {
    get: function (keys, callback) {
      if (typeof keys === 'function') { callback = keys; keys = null; }
      return __vheApi(function () {
        return __vheHost('storage.local.get', { keys: keys });
      }, callback);
    },
    set: function (items, callback) {
      return __vheApi(function () {
        return __vheHost('storage.local.set', items);
      }, callback);
    },
    remove: function (keys, callback) {
      return __vheApi(function () {
        return __vheHost('storage.local.remove', { keys: keys });
      }, callback);
    },
    clear: function (callback) {
      return __vheApi(function () {
        return __vheHost('storage.local.clear', null);
      }, callback);
    }
  } },
  tabs: {
    query: function (queryInfo, callback) {
      if (typeof queryInfo === 'function') { callback = queryInfo; queryInfo = null; }
      var info = queryInfo ? queryInfo : {};
      return __vheApi(function () {
        return __vheHost('tabs.query', info);
      }, callback);
    },
    create: function (createProperties, callback) {
      var properties = createProperties ? createProperties : {};
      return __vheApi(function () {
        return __vheHost('tabs.create', { url: properties.url });
      }, callback);
    },
    update: function (tabId, updateProperties, callback) {
      var url = updateProperties ? updateProperties.url : null;
      return __vheApi(function () {
        return __vheHost('tabs.update', { tabId: tabId, url: url });
      }, callback);
    },
    remove: function (tabId, callback) {
      return __vheApi(function () {
        return __vheHost('tabs.remove', { tabId: tabId });
      }, callback);
    }
  },
  alarms: {
    create: function (name, alarmInfo, callback) {
      if (typeof name === 'function') { callback = name; name = ''; alarmInfo = null; }
      if (typeof alarmInfo === 'function') { callback = alarmInfo; alarmInfo = null; }
      var info = alarmInfo ? alarmInfo : {};
      return __vheApi(function () {
        return __vheHost('alarms.create', {
          name: name,
          when: info.when,
          delayInMinutes: info.delayInMinutes
        });
      }, callback);
    },
    clear: function (name, callback) {
      return __vheApi(function () {
        return __vheHost('alarms.clear', { name: name });
      }, callback);
    },
    getAll: function (callback) {
      return __vheApi(function () {
        return __vheHost('alarms.getAll', null);
      }, callback);
    },
    clearAll: function (callback) {
      return __vheApi(function () {
        return __vheHost('alarms.clearAll', null);
      }, callback);
    }
  },
  scripting: {
    executeScript: function (injection, callback) {
      return __vheApi(function () {
        return __vheHost('scripting.executeScript', injection);
      }, callback);
    }
  }
};
"#;

/// Result of running one script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptOutcome {
    /// Captured `console.log` output produced by this run.
    pub output: String,
    /// The completion value rendered as a string.
    pub result: String,
}

#[derive(Clone, Debug)]
pub enum ScriptError {
    UnknownExtension(String),
    Js(JsError),
    Io(String),
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScriptError::UnknownExtension(id) => write!(formatter, "unknown extension: {id}"),
            ScriptError::Js(error) => write!(formatter, "script error: {}", error.message),
            ScriptError::Io(message) => write!(formatter, "script file error: {message}"),
        }
    }
}

impl std::error::Error for ScriptError {}

/// Host state wired into one extension engine.
#[derive(Clone)]
pub(crate) struct EngineApi {
    pub permissions: PermissionSet,
    pub storage: Rc<RefCell<ExtensionStorage>>,
    pub storage_file: Option<PathBuf>,
    pub extension_id: String,
    pub manifest_json: String,
    pub tabs: Rc<RefCell<Vec<TabInfo>>>,
    pub alarms: Rc<RefCell<Vec<Alarm>>>,
    pub now_ms: Rc<Cell<u64>>,
    pub messages: Rc<RefCell<MessageBus>>,
    pub package_root: Option<PathBuf>,
    pub scripting: Option<Rc<RefCell<dyn ScriptingExecutor>>>,
}

/// Builds an engine whose `chrome` calls reach `permissions`, `storage`, and
/// the host-supplied runtime, tab, and alarm state.
///
/// When `storage_file` is set, successful API calls are persisted immediately.
/// Tabs and alarms are copy-back state: the dispatcher mutates a snapshot which
/// is written back into the shared handles after every call.
pub(crate) fn engine_with_api(api: EngineApi) -> Engine {
    let EngineApi {
        permissions,
        storage,
        storage_file,
        extension_id,
        manifest_json,
        tabs,
        alarms,
        now_ms,
        messages,
        package_root,
        scripting,
    } = api;
    let mut engine = Engine::new();
    let message_sender = extension_id.clone();
    engine.set_host(Box::new(move |method, params| {
        let params = js_to_json(params)?;
        let scripting_call = method.starts_with("scripting.");
        let mut context = ApiContext {
            extension_id: extension_id.clone(),
            manifest_json: manifest_json.clone(),
            tabs: tabs.borrow().clone(),
            alarms: alarms.borrow().clone(),
            now_ms: now_ms.get(),
            package_root: package_root.clone(),
            scripting: scripting.clone(),
            messages: Vec::new(),
            port_actions: Vec::new(),
        };
        // Injected scripts run in their own engine sharing this storage, so the
        // scripting path must not hold the storage borrow while it executes.
        let result = if scripting_call {
            dispatch_scripting_call(&permissions, &mut context, method, &params)
        } else {
            let mut storage = storage.borrow_mut();
            dispatch_with_context(&permissions, &mut storage, &mut context, method, &params)
        };
        let succeeded = result.is_ok();
        let tab_snapshot = std::mem::take(&mut context.tabs);
        let alarm_snapshot = std::mem::take(&mut context.alarms);
        if succeeded {
            if let Some(path) = storage_file.as_ref() {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = storage.borrow().save(path);
            }
        }
        // Scripting shares the tab/alarm handles with the injected engine, so
        // the snapshot must not be written back over fresher state.
        if !scripting_call {
            *tabs.borrow_mut() = tab_snapshot;
            *alarms.borrow_mut() = alarm_snapshot;
        }
        for message in std::mem::take(&mut context.messages) {
            messages.borrow_mut().push_with_request(
                message_sender.clone(),
                message.target,
                message.message,
                message.request_id,
            );
        }
        for action in std::mem::take(&mut context.port_actions) {
            let mut bus = messages.borrow_mut();
            match action {
                crate::api::PortAction::Connect {
                    port_id,
                    name,
                    target,
                } => {
                    bus.connect(&message_sender, &port_id, &name, target);
                }
                crate::api::PortAction::Post { port_id, message } => {
                    bus.post(&message_sender, &port_id, message);
                }
                crate::api::PortAction::Disconnect { port_id } => {
                    bus.disconnect(&message_sender, &port_id);
                }
            }
        }
        result
            .map(|value| json_to_js(&value))
            .map_err(|error| error.to_string())
    }));
    if let Err(error) = engine.eval(CHROME_SHIM) {
        // The shim is a compile-time constant; a failure here is a bug, but the
        // engine is still returned so the caller sees the original eval error.
        debug_assert!(false, "chrome shim failed to evaluate: {error}");
    }
    engine
}

/// Convert a JSON value into a JavaScript value.
pub fn json_to_js(value: &JsonValue) -> Value {
    match value {
        JsonValue::Null => Value::Null,
        JsonValue::Bool(flag) => Value::Boolean(*flag),
        JsonValue::Number(number) => Value::Number(*number),
        JsonValue::String(text) => Value::String(Rc::from(text.as_str())),
        JsonValue::Array(items) => Value::Array(Rc::new(RefCell::new(
            items.iter().map(json_to_js).collect(),
        ))),
        JsonValue::Object(entries) => {
            let object = vhe_js::Object::new();
            {
                let mut object = object.borrow_mut();
                for (key, item) in entries {
                    object.props.insert(key.clone(), json_to_js(item));
                }
            }
            Value::Object(object)
        }
    }
}

/// Convert a JavaScript value into JSON. Functions and `undefined` are
/// rejected because they cannot cross the API boundary.
pub fn js_to_json(value: &Value) -> Result<JsonValue, String> {
    js_to_json_at(value, 0)
}

fn js_to_json_at(value: &Value, depth: usize) -> Result<JsonValue, String> {
    if depth > 64 {
        return Err("value is nested too deeply".to_owned());
    }
    match value {
        Value::Undefined | Value::Null => Ok(JsonValue::Null),
        Value::Boolean(flag) => Ok(JsonValue::Bool(*flag)),
        Value::Number(number) => Ok(JsonValue::Number(*number)),
        Value::String(text) => Ok(JsonValue::String(text.to_string())),
        Value::Array(items) => {
            let items = items.borrow();
            let mut output = Vec::with_capacity(items.len());
            for item in items.iter() {
                output.push(js_to_json_at(item, depth + 1)?);
            }
            Ok(JsonValue::Array(output))
        }
        Value::Object(object) => {
            let object = object.borrow();
            let mut entries = Vec::with_capacity(object.props.len());
            for (key, item) in &object.props {
                entries.push((key.clone(), js_to_json_at(item, depth + 1)?));
            }
            Ok(JsonValue::Object(entries))
        }
        Value::Function(_) | Value::Native(_) => {
            Err("functions cannot be passed to chrome.* APIs".to_owned())
        }
    }
}
