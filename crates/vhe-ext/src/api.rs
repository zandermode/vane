//! `chrome.*` API dispatch surface.
//!
//! Supported namespaces are `storage.local`, `runtime`, `tabs`, and `alarms`.
//! Every call is guarded by the extension's granted permissions, and calls
//! that are not implemented return [`ApiError::NotSupported`] instead of
//! silently pretending to work.
//!
//! `runtime` and `tabs` read host-provided state through [`ApiContext`];
//! `alarms` are evaluated against a caller-supplied `now_ms` so scheduling is
//! deterministic and testable.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::json::Value;
use crate::permissions::PermissionSet;

/// Upper bound on the source text one `scripting.executeScript` call may inject.
const MAX_INJECTION_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    PermissionDenied { permission: String },
    NotSupported { method: String },
    InvalidArguments { message: String },
    UnknownMethod { method: String },
    HostFailure { message: String },
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::PermissionDenied { permission } => {
                write!(formatter, "permission denied: {permission}")
            }
            ApiError::NotSupported { method } => {
                write!(formatter, "method not supported: {method}")
            }
            ApiError::InvalidArguments { message } => {
                write!(formatter, "invalid arguments: {message}")
            }
            ApiError::UnknownMethod { method } => write!(formatter, "unknown method: {method}"),
            ApiError::HostFailure { message } => write!(formatter, "host failure: {message}"),
        }
    }
}

impl std::error::Error for ApiError {}

/// Snapshot of one browser tab exposed to extensions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabInfo {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub active: bool,
}

/// One scheduled alarm owned by an extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alarm {
    pub name: String,
    pub scheduled_time_ms: u64,
}

/// One `chrome.scripting.executeScript` call resolved by the dispatcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptInjection {
    pub tab_id: i64,
    /// Concatenated source of every requested file.
    pub source: String,
}

/// Host hook that runs injected source against a tab's document.
///
/// The dispatcher validates the target tab, the `scripting` permission and the
/// host permission, reads the requested files and then hands the resolved
/// source to this executor. Embedders that do not register a scripting host get
/// [`ApiError::NotSupported`] instead of simulated execution.
pub trait ScriptingExecutor {
    fn execute(&mut self, injection: &ScriptInjection) -> Result<Value, String>;
}

/// A `chrome.runtime.sendMessage` call queued for the host message bus.
#[derive(Clone, Debug, PartialEq)]
pub struct OutgoingMessage {
    /// `Some(extension_id)` for a directed message, `None` to broadcast.
    pub target: Option<String>,
    pub message: Value,
    /// Correlation id used to resolve the sender's callback or promise.
    pub request_id: Option<String>,
}

/// A `chrome.runtime.connect` / port call queued for the host message bus.
#[derive(Clone, Debug, PartialEq)]
pub enum PortAction {
    Connect {
        port_id: String,
        name: String,
        target: Option<String>,
    },
    Post {
        port_id: String,
        message: Value,
    },
    Disconnect {
        port_id: String,
    },
}

/// Host-provided state for a single `chrome.*` dispatch.
pub struct ApiContext {
    pub extension_id: String,
    pub manifest_json: String,
    pub tabs: Vec<TabInfo>,
    pub alarms: Vec<Alarm>,
    /// Current host time in milliseconds since the Unix epoch.
    pub now_ms: u64,
    /// Directory of the loaded extension package, used to resolve
    /// `chrome.scripting.executeScript` `files` entries.
    pub package_root: Option<PathBuf>,
    /// Embedder hook that actually runs injected scripts.
    pub scripting: Option<Rc<RefCell<dyn ScriptingExecutor>>>,
    /// Messages queued by `chrome.runtime.sendMessage` during this dispatch.
    pub messages: Vec<OutgoingMessage>,
    /// Port operations queued by `chrome.runtime.connect`/port calls.
    pub port_actions: Vec<PortAction>,
}

impl Default for ApiContext {
    fn default() -> Self {
        Self {
            extension_id: String::new(),
            manifest_json: "{}".to_owned(),
            tabs: Vec::new(),
            alarms: Vec::new(),
            now_ms: 0,
            package_root: None,
            scripting: None,
            messages: Vec::new(),
            port_actions: Vec::new(),
        }
    }
}

/// In-memory `chrome.storage.local` for a single extension.
#[derive(Clone, Debug, Default)]
pub struct ExtensionStorage {
    entries: Vec<(String, Value)>,
}

impl ExtensionStorage {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    pub fn set(&mut self, key: String, value: Value) {
        if let Some(entry) = self.entries.iter_mut().find(|(name, _)| *name == key) {
            entry.1 = value;
        } else {
            self.entries.push((key, value));
        }
    }

    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|(name, _)| name != key);
        before != self.entries.len()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterate stored key/value pairs in insertion order.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.entries
            .iter()
            .map(|(name, value)| (name.as_str(), value))
    }

    /// Serialize as a JSON object.
    pub fn to_json(&self) -> String {
        let mut output = String::from("{");
        for (index, (name, value)) in self.entries.iter().enumerate() {
            if index > 0 {
                output.push(',');
            }
            output.push_str(&Value::String(name.clone()).to_json());
            output.push(':');
            output.push_str(&value.to_json());
        }
        output.push('}');
        output
    }

    /// Parse a JSON object written by [`ExtensionStorage::to_json`].
    pub fn from_json(text: &str) -> Result<Self, String> {
        match crate::json::parse(text) {
            Ok(Value::Object(entries)) => Ok(ExtensionStorage { entries }),
            Ok(_) => Err("extension storage must be a JSON object".to_owned()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Persist the storage area as JSON.
    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        std::fs::write(path, self.to_json())
    }

    /// Load a storage area written by [`ExtensionStorage::save`].
    pub fn load(path: &std::path::Path) -> std::io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        ExtensionStorage::from_json(&text)
            .map_err(|message| std::io::Error::new(std::io::ErrorKind::InvalidData, message))
    }
}

fn permission_for(method: &str) -> Option<&'static str> {
    if method.starts_with("storage.") {
        Some("storage")
    } else if method.starts_with("tabs.") {
        Some("tabs")
    } else if method.starts_with("alarms.") {
        Some("alarms")
    } else if method.starts_with("scripting.") {
        Some("scripting")
    } else if method.starts_with("activeTab.") {
        Some("activeTab")
    } else {
        None
    }
}

/// Dispatches a `chrome.*` call against the given storage instance.
///
/// Kept for callers that only need storage; runtime identifiers, tabs, and
/// alarms use an empty [`ApiContext`].
pub fn dispatch(
    permissions: &PermissionSet,
    storage: &mut ExtensionStorage,
    method: &str,
    params: &Value,
) -> Result<Value, ApiError> {
    let mut context = ApiContext::default();
    dispatch_with_context(permissions, storage, &mut context, method, params)
}

/// Dispatches a `chrome.*` call with host-provided runtime, tab, and alarm state.
pub fn dispatch_with_context(
    permissions: &PermissionSet,
    storage: &mut ExtensionStorage,
    context: &mut ApiContext,
    method: &str,
    params: &Value,
) -> Result<Value, ApiError> {
    if method.starts_with("scripting.") {
        return dispatch_scripting_call(permissions, context, method, params);
    }
    if let Some(permission) = permission_for(method) {
        if !permissions.has_permission(permission) {
            return Err(ApiError::PermissionDenied {
                permission: permission.to_owned(),
            });
        }
    }
    match method {
        "storage.local.get" => storage_get(storage, params),
        "storage.local.set" => storage_set(storage, params),
        "storage.local.remove" => storage_remove(storage, params),
        "storage.local.clear" => {
            storage.clear();
            Ok(Value::Null)
        }
        "runtime.id" => Ok(Value::String(context.extension_id.clone())),
        "runtime.getManifest" => Ok(Value::String(context.manifest_json.clone())),
        "runtime.getURL" => runtime_get_url(context, params),
        "runtime.sendMessage" => runtime_send_message(context, params),
        "runtime.connect" => runtime_connect(context, params),
        "runtime.portPost" => runtime_port_post(context, params),
        "runtime.portDisconnect" => runtime_port_disconnect(context, params),
        "tabs.query" => tabs_query(context, params),
        "tabs.create" => tabs_create(context, params),
        "tabs.update" => tabs_update(context, params),
        "tabs.remove" => tabs_remove(context, params),
        "alarms.create" => alarms_create(context, params),
        "alarms.clear" => alarms_clear(context, params),
        "alarms.getAll" => Ok(alarms_get_all(context)),
        "alarms.clearAll" => Ok(alarms_clear_all(context)),
        other => {
            // Recognised namespaces that exist in Chrome but are not yet
            // implemented return NotSupported; unknown namespaces are Unknown.
            if other.contains('.') {
                Err(ApiError::NotSupported {
                    method: other.to_owned(),
                })
            } else {
                Err(ApiError::UnknownMethod {
                    method: other.to_owned(),
                })
            }
        }
    }
}

fn runtime_get_url(context: &ApiContext, params: &Value) -> Result<Value, ApiError> {
    let path = required_string(params, "path")?;
    let trimmed = path.trim_start_matches('/');
    let url = if trimmed.is_empty() {
        format!("chrome-extension://{}/", context.extension_id)
    } else {
        format!("chrome-extension://{}/{}", context.extension_id, trimmed)
    };
    Ok(Value::String(url))
}

/// Queues a message for [`crate::runtime::ExtensionHost::pump_messages`].
///
/// There is no event loop, so the call itself returns `null` immediately and
/// listeners run on the next explicit pump.
fn runtime_send_message(context: &mut ApiContext, params: &Value) -> Result<Value, ApiError> {
    let message = params
        .get("message")
        .ok_or_else(|| invalid_arguments("runtime.sendMessage requires a message"))?
        .clone();
    let target = match params.get("extensionId") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.clone()),
        Some(_) => return Err(invalid_arguments("extensionId must be a string or null")),
    };
    let request_id = match params.get("requestId") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.clone()),
        Some(_) => return Err(invalid_arguments("requestId must be a string or null")),
    };
    context.messages.push(OutgoingMessage {
        target,
        message,
        request_id,
    });
    Ok(Value::Null)
}

fn runtime_connect(context: &mut ApiContext, params: &Value) -> Result<Value, ApiError> {
    let port_id = required_string(params, "portId")?;
    let name = optional_string(params, "name")?.unwrap_or_default();
    let target = match params.get("extensionId") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.clone()),
        Some(_) => return Err(invalid_arguments("extensionId must be a string or null")),
    };
    context.port_actions.push(PortAction::Connect {
        port_id: port_id.to_owned(),
        name,
        target,
    });
    Ok(Value::Null)
}

fn runtime_port_post(context: &mut ApiContext, params: &Value) -> Result<Value, ApiError> {
    let port_id = required_string(params, "portId")?;
    let message = params
        .get("message")
        .ok_or_else(|| invalid_arguments("runtime.portPost requires a message"))?
        .clone();
    context.port_actions.push(PortAction::Post {
        port_id: port_id.to_owned(),
        message,
    });
    Ok(Value::Null)
}

fn runtime_port_disconnect(context: &mut ApiContext, params: &Value) -> Result<Value, ApiError> {
    let port_id = required_string(params, "portId")?;
    context.port_actions.push(PortAction::Disconnect {
        port_id: port_id.to_owned(),
    });
    Ok(Value::Null)
}

/// Dispatches a `chrome.scripting.*` call.
///
/// This is separate from the storage dispatcher because an injected script runs
/// in a different engine which needs the same [`ExtensionStorage`]; callers that
/// route through here must not hold a storage borrow.
pub fn dispatch_scripting_call(
    permissions: &PermissionSet,
    context: &mut ApiContext,
    method: &str,
    params: &Value,
) -> Result<Value, ApiError> {
    if !permissions.has_permission("scripting") {
        return Err(ApiError::PermissionDenied {
            permission: "scripting".to_owned(),
        });
    }
    match method {
        "scripting.executeScript" => scripting_execute_script(permissions, context, params),
        other => Err(ApiError::NotSupported {
            method: other.to_owned(),
        }),
    }
}

fn scripting_execute_script(
    permissions: &PermissionSet,
    context: &ApiContext,
    params: &Value,
) -> Result<Value, ApiError> {
    let target = params
        .get("target")
        .ok_or_else(|| invalid_arguments("scripting.executeScript requires a target"))?;
    let tab_id = required_i64(target, "tabId")?;
    let tab_url = context
        .tabs
        .iter()
        .find(|tab| tab.id == tab_id)
        .map(|tab| tab.url.clone())
        .ok_or_else(|| invalid_arguments(format!("no tab with id {tab_id}")))?;
    if !permissions.can_access_url(&tab_url) {
        return Err(ApiError::PermissionDenied {
            permission: format!("host permission for {tab_url}"),
        });
    }
    let files = match params.get("files") {
        Some(Value::Array(values)) if !values.is_empty() => {
            let mut files = Vec::with_capacity(values.len());
            for value in values {
                files.push(
                    value
                        .as_str()
                        .ok_or_else(|| invalid_arguments("files entries must be strings"))?
                        .to_owned(),
                );
            }
            files
        }
        _ => {
            // `func` cannot cross the JSON boundary and is therefore never
            // accepted; only file injections are implemented.
            return Err(ApiError::NotSupported {
                method: "scripting.executeScript without files".to_owned(),
            });
        }
    };
    let package_root = context
        .package_root
        .as_deref()
        .ok_or_else(|| ApiError::NotSupported {
            method: "scripting.executeScript requires an extension package directory".to_owned(),
        })?;
    let executor = context
        .scripting
        .as_ref()
        .ok_or_else(|| ApiError::NotSupported {
            method: "scripting.executeScript requires a registered scripting host".to_owned(),
        })?;
    let mut source = String::new();
    for file in &files {
        source.push_str(&read_script_file(package_root, file)?);
        source.push('\n');
    }
    if source.len() > MAX_INJECTION_BYTES {
        return Err(invalid_arguments(format!(
            "scripting.executeScript source exceeds {MAX_INJECTION_BYTES} bytes"
        )));
    }
    let result = executor
        .borrow_mut()
        .execute(&ScriptInjection { tab_id, source })
        .map_err(|message| ApiError::HostFailure { message })?;
    Ok(Value::Array(vec![Value::Object(vec![
        ("frameId".to_owned(), Value::Number(0.0)),
        ("result".to_owned(), result),
    ])]))
}

fn read_script_file(root: &Path, relative: &str) -> Result<String, ApiError> {
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.contains('\\')
        || relative
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(invalid_arguments(format!("unsafe script path: {relative}")));
    }
    let mut path = root.to_path_buf();
    for segment in relative.split('/') {
        path.push(segment);
    }
    let bytes = std::fs::read(&path)
        .map_err(|error| invalid_arguments(format!("failed to read {relative}: {error}")))?;
    String::from_utf8(bytes)
        .map_err(|_| invalid_arguments(format!("{relative} is not valid UTF-8")))
}

fn tabs_query(context: &ApiContext, params: &Value) -> Result<Value, ApiError> {
    let active = match params.get("active") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => {
            return Err(invalid_arguments(
                "tabs.query active filter must be a boolean",
            ));
        }
    };
    let tabs = context
        .tabs
        .iter()
        .filter(|tab| match active {
            None => true,
            Some(wanted) => tab.active == wanted,
        })
        .map(tab_to_value)
        .collect();
    Ok(Value::Array(tabs))
}

fn tabs_create(context: &mut ApiContext, params: &Value) -> Result<Value, ApiError> {
    let url = required_string(params, "url")?.to_owned();
    let id = context.tabs.iter().map(|tab| tab.id).max().unwrap_or(0) + 1;
    for tab in &mut context.tabs {
        tab.active = false;
    }
    let tab = TabInfo {
        id,
        url: url.clone(),
        title: url,
        active: true,
    };
    let value = tab_to_value(&tab);
    context.tabs.push(tab);
    Ok(value)
}

fn tabs_update(context: &mut ApiContext, params: &Value) -> Result<Value, ApiError> {
    let tab_id = required_i64(params, "tabId")?;
    let url = required_string(params, "url")?.to_owned();
    let tab = context
        .tabs
        .iter_mut()
        .find(|tab| tab.id == tab_id)
        .ok_or_else(|| invalid_arguments(format!("no tab with id {tab_id}")))?;
    tab.url.clone_from(&url);
    tab.title = url;
    Ok(tab_to_value(tab))
}

fn tabs_remove(context: &mut ApiContext, params: &Value) -> Result<Value, ApiError> {
    let tab_id = required_i64(params, "tabId")?;
    let before = context.tabs.len();
    context.tabs.retain(|tab| tab.id != tab_id);
    if context.tabs.len() == before {
        return Err(invalid_arguments(format!("no tab with id {tab_id}")));
    }
    Ok(Value::Null)
}

fn alarms_create(context: &mut ApiContext, params: &Value) -> Result<Value, ApiError> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let when = optional_number(params, "when")?;
    let delay_in_minutes = optional_number(params, "delayInMinutes")?;
    let scheduled_time_ms = if let Some(when) = when {
        when
    } else if let Some(delay) = delay_in_minutes {
        context.now_ms as f64 + delay * 60_000.0
    } else {
        return Err(invalid_arguments(
            "alarms.create requires when or delayInMinutes",
        ));
    };
    if !scheduled_time_ms.is_finite() || scheduled_time_ms < 0.0 {
        return Err(invalid_arguments(
            "alarm schedule must be a non-negative finite number",
        ));
    }
    let scheduled_time_ms = scheduled_time_ms as u64;
    if let Some(existing) = context.alarms.iter_mut().find(|alarm| alarm.name == name) {
        existing.scheduled_time_ms = scheduled_time_ms;
    } else {
        context.alarms.push(Alarm {
            name,
            scheduled_time_ms,
        });
    }
    Ok(Value::Null)
}

fn alarms_clear(context: &mut ApiContext, params: &Value) -> Result<Value, ApiError> {
    let name = required_string(params, "name")?;
    let before = context.alarms.len();
    context.alarms.retain(|alarm| alarm.name != name);
    Ok(Value::Bool(context.alarms.len() != before))
}

fn alarms_get_all(context: &ApiContext) -> Value {
    Value::Array(
        context
            .alarms
            .iter()
            .map(|alarm| {
                Value::Object(vec![
                    ("name".to_owned(), Value::String(alarm.name.clone())),
                    (
                        "scheduledTime".to_owned(),
                        Value::Number(alarm.scheduled_time_ms as f64),
                    ),
                ])
            })
            .collect(),
    )
}

fn alarms_clear_all(context: &mut ApiContext) -> Value {
    let cleared = !context.alarms.is_empty();
    context.alarms.clear();
    Value::Bool(cleared)
}

fn tab_to_value(tab: &TabInfo) -> Value {
    Value::Object(vec![
        ("id".to_owned(), Value::Number(tab.id as f64)),
        ("url".to_owned(), Value::String(tab.url.clone())),
        ("title".to_owned(), Value::String(tab.title.clone())),
        ("active".to_owned(), Value::Bool(tab.active)),
    ])
}

fn required_string<'a>(params: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_arguments(format!("{key} must be a string")))
}

fn optional_string(params: &Value, key: &str) -> Result<Option<String>, ApiError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(invalid_arguments(format!("{key} must be a string"))),
    }
}

fn required_i64(params: &Value, key: &str) -> Result<i64, ApiError> {
    let value = params
        .get(key)
        .and_then(Value::as_number)
        .ok_or_else(|| invalid_arguments(format!("{key} must be a number")))?;
    if !value.is_finite() || value.fract() != 0.0 {
        return Err(invalid_arguments(format!("{key} must be an integer")));
    }
    Ok(value as i64)
}

fn optional_number(params: &Value, key: &str) -> Result<Option<f64>, ApiError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(value)) => Ok(Some(*value)),
        Some(_) => Err(invalid_arguments(format!("{key} must be a number"))),
    }
}

fn invalid_arguments(message: impl Into<String>) -> ApiError {
    ApiError::InvalidArguments {
        message: message.into(),
    }
}

fn keys_from(params: &Value) -> Result<Option<Vec<String>>, ApiError> {
    match params.get("keys") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(key)) => Ok(Some(vec![key.clone()])),
        Some(Value::Array(values)) => {
            let mut keys = Vec::with_capacity(values.len());
            for value in values {
                keys.push(
                    value
                        .as_str()
                        .ok_or_else(|| ApiError::InvalidArguments {
                            message: "keys array must contain strings".to_owned(),
                        })?
                        .to_owned(),
                );
            }
            Ok(Some(keys))
        }
        Some(_) => Err(ApiError::InvalidArguments {
            message: "keys must be null, a string, or an array".to_owned(),
        }),
    }
}

fn storage_get(storage: &ExtensionStorage, params: &Value) -> Result<Value, ApiError> {
    let keys = keys_from(params)?;
    let mut entries = Vec::new();
    match keys {
        None => {
            for (key, value) in &storage.entries {
                entries.push((key.clone(), value.clone()));
            }
        }
        Some(keys) => {
            for key in keys {
                if let Some(value) = storage.get(&key) {
                    entries.push((key, value.clone()));
                }
            }
        }
    }
    Ok(Value::Object(entries))
}

fn storage_set(storage: &mut ExtensionStorage, params: &Value) -> Result<Value, ApiError> {
    let Value::Object(entries) = params else {
        return Err(ApiError::InvalidArguments {
            message: "storage.local.set expects an object".to_owned(),
        });
    };
    for (key, value) in entries {
        storage.set(key.clone(), value.clone());
    }
    Ok(Value::Null)
}

fn storage_remove(storage: &mut ExtensionStorage, params: &Value) -> Result<Value, ApiError> {
    let keys = keys_from(params)?.ok_or_else(|| ApiError::InvalidArguments {
        message: "storage.local.remove requires keys".to_owned(),
    })?;
    for key in keys {
        storage.remove(&key);
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    fn permissions(permissions: &[&str]) -> PermissionSet {
        let owned: Vec<String> = permissions
            .iter()
            .map(|value| (*value).to_owned())
            .collect();
        PermissionSet::from_lists(&owned, &[]).unwrap()
    }

    #[test]
    fn storage_round_trips_values() {
        let perms = permissions(&["storage"]);
        let mut storage = ExtensionStorage::default();

        let set = parse(r#"{"theme":"dark","count":3}"#).unwrap();
        dispatch(&perms, &mut storage, "storage.local.set", &set).unwrap();

        let get = parse(r#"{"keys":["theme","missing"]}"#).unwrap();
        let result = dispatch(&perms, &mut storage, "storage.local.get", &get).unwrap();
        assert_eq!(result.get("theme").and_then(Value::as_str), Some("dark"));
        assert!(result.get("missing").is_none());

        let remove = parse(r#"{"keys":"theme"}"#).unwrap();
        dispatch(&perms, &mut storage, "storage.local.remove", &remove).unwrap();
        assert!(storage.get("theme").is_none());
        assert_eq!(storage.len(), 1);
    }

    #[test]
    fn missing_permission_is_denied_before_dispatch() {
        let perms = permissions(&[]);
        let mut storage = ExtensionStorage::default();
        let error = dispatch(&perms, &mut storage, "storage.local.get", &Value::Null).unwrap_err();
        assert_eq!(
            error,
            ApiError::PermissionDenied {
                permission: "storage".to_owned()
            }
        );
    }

    #[test]
    fn storage_serializes_and_persists() {
        let mut storage = ExtensionStorage::default();
        storage.set("name".to_owned(), Value::String("vantheor".to_owned()));
        storage.set("count".to_owned(), Value::Number(2.0));
        storage.set(
            "nested".to_owned(),
            parse(r#"{"a":[1,true,null]}"#).unwrap(),
        );

        let restored = ExtensionStorage::from_json(&storage.to_json()).unwrap();
        assert_eq!(restored.len(), 3);
        assert_eq!(
            restored.get("nested").unwrap().to_json(),
            storage.get("nested").unwrap().to_json()
        );

        let path = std::env::temp_dir().join(format!(
            "vhe-ext-storage-{}-{}.json",
            std::process::id(),
            storage.len()
        ));
        storage.save(&path).unwrap();
        let loaded = ExtensionStorage::load(&path).unwrap();
        assert_eq!(loaded.to_json(), storage.to_json());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn storage_rejects_non_object_json() {
        assert!(ExtensionStorage::from_json("[1,2]").is_err());
        assert!(ExtensionStorage::from_json("not json").is_err());
    }

    fn context() -> ApiContext {
        ApiContext {
            extension_id: "mockedidmockedidmockedidmockedid".to_owned(),
            manifest_json: r#"{"name":"demo","version":"1.0.0"}"#.to_owned(),
            tabs: vec![
                TabInfo {
                    id: 1,
                    url: "https://first.example/".to_owned(),
                    title: "First".to_owned(),
                    active: true,
                },
                TabInfo {
                    id: 2,
                    url: "https://second.example/".to_owned(),
                    title: "Second".to_owned(),
                    active: false,
                },
            ],
            alarms: Vec::new(),
            now_ms: 1_000,
            package_root: None,
            scripting: None,
            messages: Vec::new(),
            port_actions: Vec::new(),
        }
    }

    #[test]
    fn runtime_apis_expose_identity_and_urls() {
        let perms = permissions(&[]);
        let mut storage = ExtensionStorage::default();
        let mut context = context();
        let id = context.extension_id.clone();

        let result = dispatch_with_context(
            &perms,
            &mut storage,
            &mut context,
            "runtime.id",
            &Value::Null,
        )
        .unwrap();
        assert_eq!(result.as_str(), Some(id.as_str()));

        let result = dispatch_with_context(
            &perms,
            &mut storage,
            &mut context,
            "runtime.getManifest",
            &Value::Null,
        )
        .unwrap();
        assert_eq!(result.as_str(), Some(context.manifest_json.as_str()));

        let path = parse(r#"{"path":"/pages/app.html"}"#).unwrap();
        let result =
            dispatch_with_context(&perms, &mut storage, &mut context, "runtime.getURL", &path)
                .unwrap();
        let expected = format!("chrome-extension://{id}/pages/app.html");
        assert_eq!(result.as_str(), Some(expected.as_str()));
    }

    #[test]
    fn tabs_apis_operate_on_host_snapshots() {
        let perms = permissions(&["tabs"]);
        let mut storage = ExtensionStorage::default();
        let mut context = context();

        let all = dispatch_with_context(
            &perms,
            &mut storage,
            &mut context,
            "tabs.query",
            &parse("{}").unwrap(),
        )
        .unwrap();
        let Value::Array(tabs) = &all else {
            panic!("expected a tab array");
        };
        assert_eq!(tabs.len(), 2);

        let created = dispatch_with_context(
            &perms,
            &mut storage,
            &mut context,
            "tabs.create",
            &parse(r#"{"url":"https://new.example/"}"#).unwrap(),
        )
        .unwrap();
        assert_eq!(created.get("id").and_then(Value::as_number), Some(3.0));
        assert_eq!(created.get("active").and_then(Value::as_bool), Some(true));
        assert_eq!(context.tabs.len(), 3);
        assert!(!context.tabs[0].active);
        assert_eq!(context.tabs[2].url, "https://new.example/");

        let updated = dispatch_with_context(
            &perms,
            &mut storage,
            &mut context,
            "tabs.update",
            &parse(r#"{"tabId":3,"url":"https://changed.example/"}"#).unwrap(),
        )
        .unwrap();
        assert_eq!(
            updated.get("url").and_then(Value::as_str),
            Some("https://changed.example/")
        );
        assert_eq!(context.tabs[2].url, "https://changed.example/");

        dispatch_with_context(
            &perms,
            &mut storage,
            &mut context,
            "tabs.remove",
            &parse(r#"{"tabId":3}"#).unwrap(),
        )
        .unwrap();
        assert_eq!(context.tabs.len(), 2);

        let error = dispatch_with_context(
            &perms,
            &mut storage,
            &mut context,
            "tabs.remove",
            &parse(r#"{"tabId":99}"#).unwrap(),
        )
        .unwrap_err();
        assert!(matches!(error, ApiError::InvalidArguments { .. }));
    }

    #[test]
    fn alarms_use_the_context_clock() {
        let perms = permissions(&["alarms"]);
        let mut storage = ExtensionStorage::default();
        let mut context = context();

        dispatch_with_context(
            &perms,
            &mut storage,
            &mut context,
            "alarms.create",
            &parse(r#"{"name":"refresh","delayInMinutes":2}"#).unwrap(),
        )
        .unwrap();
        assert_eq!(context.alarms.len(), 1);
        assert_eq!(context.alarms[0].scheduled_time_ms, 121_000);

        let all = dispatch_with_context(
            &perms,
            &mut storage,
            &mut context,
            "alarms.getAll",
            &Value::Null,
        )
        .unwrap();
        let Value::Array(alarms) = &all else {
            panic!("expected an alarm array");
        };
        assert_eq!(alarms.len(), 1);
        assert_eq!(
            alarms[0].get("name").and_then(Value::as_str),
            Some("refresh")
        );
        assert_eq!(
            alarms[0].get("scheduledTime").and_then(Value::as_number),
            Some(121_000.0)
        );

        dispatch_with_context(
            &perms,
            &mut storage,
            &mut context,
            "alarms.create",
            &parse(r#"{"name":"refresh","when":5000}"#).unwrap(),
        )
        .unwrap();
        assert_eq!(context.alarms.len(), 1);
        assert_eq!(context.alarms[0].scheduled_time_ms, 5_000);

        let cleared = dispatch_with_context(
            &perms,
            &mut storage,
            &mut context,
            "alarms.clear",
            &parse(r#"{"name":"refresh"}"#).unwrap(),
        )
        .unwrap();
        assert_eq!(cleared.as_bool(), Some(true));
        assert!(context.alarms.is_empty());

        let cleared = dispatch_with_context(
            &perms,
            &mut storage,
            &mut context,
            "alarms.clearAll",
            &Value::Null,
        )
        .unwrap();
        assert_eq!(cleared.as_bool(), Some(false));

        let error = dispatch_with_context(
            &perms,
            &mut storage,
            &mut context,
            "alarms.create",
            &parse(r#"{"name":"broken"}"#).unwrap(),
        )
        .unwrap_err();
        assert!(matches!(error, ApiError::InvalidArguments { .. }));
    }

    #[test]
    fn alarms_require_permission() {
        let perms = permissions(&[]);
        let mut storage = ExtensionStorage::default();
        let mut context = context();
        let error = dispatch_with_context(
            &perms,
            &mut storage,
            &mut context,
            "alarms.getAll",
            &Value::Null,
        )
        .unwrap_err();
        assert_eq!(
            error,
            ApiError::PermissionDenied {
                permission: "alarms".to_owned()
            }
        );
    }
}
