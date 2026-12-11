//! Extension host: loading, isolation contexts and request dispatch.
//!
//! The host owns one [`ExtensionStorage`] per extension and enforces that a
//! request may only reach the extension it names. Service-worker and content
//! script execution each get their own [`Engine`] so they never share globals
//! with the browser or with each other.

use std::cell::{Cell, Ref, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use vhe_js::Engine;

use crate::api::{
    Alarm, ApiContext, ExtensionStorage, ScriptingExecutor, TabInfo, dispatch_scripting_call,
    dispatch_with_context,
};
use crate::ipc::{ExtensionRequest, ExtensionResponse};
use crate::manifest::{BackgroundType, ContentScript, Manifest, ManifestError, RunAt};
use crate::messaging::{MessageBus, QueuedMessage};
use crate::permissions::{HostPattern, PermissionSet};
use crate::script::{EngineApi, ScriptError, ScriptOutcome, engine_with_api};
use crate::scripting::{DomScriptingHost, TabDocuments};

/// Isolated JavaScript execution boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionContext {
    ServiceWorker,
    ContentScript,
}

pub struct LoadedExtension {
    pub id: String,
    pub manifest: Manifest,
    pub permissions: PermissionSet,
    pub storage: Rc<RefCell<ExtensionStorage>>,
    storage_file: Option<PathBuf>,
    tabs: Rc<RefCell<Vec<TabInfo>>>,
    alarms: Rc<RefCell<Vec<Alarm>>>,
    now_ms: Rc<Cell<u64>>,
    messages: Rc<RefCell<MessageBus>>,
    package_root: Option<PathBuf>,
    scripting: Option<Rc<RefCell<dyn ScriptingExecutor>>>,
    service_worker_engine: Option<Engine>,
    content_script_engine: Option<Engine>,
    /// Whether the background service worker is currently alive. Suspension
    /// drops the engine; waking re-runs the background script.
    service_worker_running: bool,
}

impl LoadedExtension {
    /// Returns the context's engine, creating it (with the `chrome` shim wired
    /// to this extension's permissions, storage, tabs, and alarms) on first use.
    fn engine(&mut self, context: ExecutionContext) -> &mut Engine {
        let slot = match context {
            ExecutionContext::ServiceWorker => &mut self.service_worker_engine,
            ExecutionContext::ContentScript => &mut self.content_script_engine,
        };
        if slot.is_none() {
            *slot = Some(engine_with_api(EngineApi {
                permissions: self.permissions.clone(),
                storage: Rc::clone(&self.storage),
                storage_file: self.storage_file.clone(),
                extension_id: self.id.clone(),
                manifest_json: self.manifest.to_json(),
                tabs: Rc::clone(&self.tabs),
                alarms: Rc::clone(&self.alarms),
                now_ms: Rc::clone(&self.now_ms),
                messages: Rc::clone(&self.messages),
                package_root: self.package_root.clone(),
                scripting: self.scripting.clone(),
            }));
        }
        slot.as_mut().expect("engine was just initialised")
    }

    /// Directory this extension was loaded from, when it was loaded by path.
    pub fn package_root(&self) -> Option<&Path> {
        self.package_root.as_deref()
    }

    /// Drops the engine for `context`, so the next access creates a fresh one.
    /// Used by service-worker suspension and wake-up.
    fn reset_engine(&mut self, context: ExecutionContext) {
        match context {
            ExecutionContext::ServiceWorker => self.service_worker_engine = None,
            ExecutionContext::ContentScript => self.content_script_engine = None,
        }
    }

    fn background_source(&self) -> Option<PathBuf> {
        let worker = self.manifest.background_service_worker.as_ref()?;
        let root = self.package_root.as_ref()?;
        Some(root.join(worker))
    }

    /// Builds the executor used by `chrome.scripting.executeScript`, sharing
    /// this extension's API state and the supplied tab documents.
    fn scripting_host(&self, documents: &TabDocuments) -> DomScriptingHost {
        DomScriptingHost::new(
            EngineApi {
                permissions: self.permissions.clone(),
                storage: Rc::clone(&self.storage),
                storage_file: self.storage_file.clone(),
                extension_id: self.id.clone(),
                manifest_json: self.manifest.to_json(),
                tabs: Rc::clone(&self.tabs),
                alarms: Rc::clone(&self.alarms),
                now_ms: Rc::clone(&self.now_ms),
                messages: Rc::clone(&self.messages),
                package_root: self.package_root.clone(),
                scripting: None,
            },
            Rc::clone(documents),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadError {
    Manifest(ManifestError),
    Permission(String),
    Storage(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Manifest(error) => write!(formatter, "manifest error: {error}"),
            LoadError::Permission(message) => write!(formatter, "permission error: {message}"),
            LoadError::Storage(message) => write!(formatter, "storage error: {message}"),
        }
    }
}

impl std::error::Error for LoadError {}

/// Owns all loaded extensions for the current browser session.
#[derive(Default)]
pub struct ExtensionHost {
    extensions: Vec<LoadedExtension>,
    profile: Option<PathBuf>,
    tabs: Rc<RefCell<Vec<TabInfo>>>,
    now_ms: Rc<Cell<u64>>,
    messages: Rc<RefCell<MessageBus>>,
    scripting_documents: Option<TabDocuments>,
}

impl ExtensionHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a host that persists extension storage under `profile`.
    pub fn with_profile(profile: impl Into<PathBuf>) -> Self {
        Self {
            extensions: Vec::new(),
            profile: Some(profile.into()),
            tabs: Rc::new(RefCell::new(Vec::new())),
            now_ms: Rc::new(Cell::new(0)),
            messages: Rc::new(RefCell::new(MessageBus::new())),
            scripting_documents: None,
        }
    }

    /// Replaces the host's tab snapshot with the browser's current tabs.
    pub fn set_tabs(&mut self, tabs: Vec<TabInfo>) {
        *self.tabs.borrow_mut() = tabs;
    }

    /// Returns the current tab snapshot.
    pub fn tabs(&self) -> Vec<TabInfo> {
        self.tabs.borrow().clone()
    }

    /// Sets the clock used by `chrome.alarms` scheduling for new engines.
    pub fn set_now_ms(&mut self, now_ms: u64) {
        self.now_ms.set(now_ms);
    }

    /// Returns the clock used by `chrome.alarms` scheduling.
    pub fn now_ms(&self) -> u64 {
        self.now_ms.get()
    }

    /// Returns the pending alarms for one extension.
    pub fn alarms(&self, id: &str) -> Vec<Alarm> {
        self.get(id)
            .map(|extension| extension.alarms.borrow().clone())
            .unwrap_or_default()
    }

    fn storage_path(&self, extension_id: &str) -> Option<PathBuf> {
        let profile = self.profile.as_ref()?;
        Some(
            profile
                .join("extensions")
                .join(storage_directory_name(extension_id))
                .join("storage.json"),
        )
    }

    pub fn load(&mut self, manifest_bytes: &[u8]) -> Result<String, LoadError> {
        let manifest = Manifest::from_slice(manifest_bytes).map_err(LoadError::Manifest)?;
        self.load_manifest(manifest)
    }

    pub fn load_manifest(&mut self, manifest: Manifest) -> Result<String, LoadError> {
        let permissions = manifest
            .permission_set()
            .map_err(|error| LoadError::Permission(error.message))?;
        let id = manifest.extension_id();
        if self.extensions.iter().any(|extension| extension.id == id) {
            return Err(LoadError::Permission(format!(
                "extension {id} is already loaded"
            )));
        }
        let storage_file = self.storage_path(&id);
        let storage = match storage_file.as_deref() {
            Some(path) => match ExtensionStorage::load(path) {
                Ok(storage) => storage,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    ExtensionStorage::default()
                }
                Err(error) => return Err(LoadError::Storage(error.to_string())),
            },
            None => ExtensionStorage::default(),
        };
        self.extensions.push(LoadedExtension {
            id: id.clone(),
            manifest,
            permissions,
            storage: Rc::new(RefCell::new(storage)),
            storage_file,
            tabs: Rc::clone(&self.tabs),
            alarms: Rc::new(RefCell::new(Vec::new())),
            now_ms: Rc::clone(&self.now_ms),
            messages: Rc::clone(&self.messages),
            package_root: None,
            scripting: None,
            service_worker_engine: None,
            content_script_engine: None,
            service_worker_running: false,
        });
        self.attach_scripting_host(&id);
        Ok(id)
    }

    /// Loads `<directory>/manifest.json` and records the directory as the
    /// package root used to resolve `chrome.scripting.executeScript` files.
    pub fn load_from_dir(&mut self, directory: impl AsRef<Path>) -> Result<String, LoadError> {
        let directory = directory.as_ref();
        let manifest_bytes = std::fs::read(directory.join("manifest.json"))
            .map_err(|error| LoadError::Storage(error.to_string()))?;
        let id = self.load(&manifest_bytes)?;
        if let Some(extension) = self
            .extensions
            .iter_mut()
            .find(|extension| extension.id == id)
        {
            extension.package_root = Some(directory.to_path_buf());
        }
        Ok(id)
    }

    /// Registers the tab documents that `chrome.scripting.executeScript` runs
    /// against. Without this, scripting calls report `NotSupported`.
    pub fn set_scripting_documents(&mut self, documents: TabDocuments) {
        for extension in &mut self.extensions {
            let host = extension.scripting_host(&documents);
            extension.scripting = Some(Rc::new(RefCell::new(host)));
        }
        self.scripting_documents = Some(documents);
    }

    fn attach_scripting_host(&mut self, id: &str) {
        let Some(documents) = self.scripting_documents.clone() else {
            return;
        };
        if let Some(extension) = self
            .extensions
            .iter_mut()
            .find(|extension| extension.id == id)
        {
            let host = extension.scripting_host(&documents);
            extension.scripting = Some(Rc::new(RefCell::new(host)));
        }
    }

    pub fn get(&self, id: &str) -> Option<&LoadedExtension> {
        self.extensions.iter().find(|extension| extension.id == id)
    }

    pub fn storage(&self, id: &str) -> Option<Ref<'_, ExtensionStorage>> {
        self.get(id).map(|extension| extension.storage.borrow())
    }

    /// Persist one extension's storage immediately.
    pub fn save_storage(&self, id: &str) -> std::io::Result<()> {
        let Some(path) = self.storage_path(id) else {
            return Ok(());
        };
        let Some(extension) = self.get(id) else {
            return Ok(());
        };
        save_storage_to(&path, &extension.storage)
    }

    pub fn extension_count(&self) -> usize {
        self.extensions.len()
    }

    pub fn ids(&self) -> Vec<&str> {
        self.extensions
            .iter()
            .map(|extension| extension.id.as_str())
            .collect()
    }

    /// Routes a request to exactly the extension it names and dispatches the
    /// `chrome.*` call through that extension's permission, storage, tab, and
    /// alarm state.
    pub fn handle_request(&mut self, request: &ExtensionRequest) -> ExtensionResponse {
        let path = self.storage_path(&request.extension_id);
        let Some(extension) = self
            .extensions
            .iter_mut()
            .find(|extension| extension.id == request.extension_id)
        else {
            return ExtensionResponse::error(format!(
                "unknown extension: {}",
                request.extension_id
            ));
        };
        let scripting_call = request.method.starts_with("scripting.");
        let mut context = ApiContext {
            extension_id: extension.id.clone(),
            manifest_json: extension.manifest.to_json(),
            tabs: self.tabs.borrow().clone(),
            alarms: extension.alarms.borrow().clone(),
            now_ms: self.now_ms.get(),
            package_root: extension.package_root.clone(),
            scripting: extension.scripting.clone(),
            messages: Vec::new(),
            port_actions: Vec::new(),
        };
        let result = if scripting_call {
            dispatch_scripting_call(
                &extension.permissions,
                &mut context,
                &request.method,
                &request.params,
            )
        } else {
            dispatch_with_context(
                &extension.permissions,
                &mut extension.storage.borrow_mut(),
                &mut context,
                &request.method,
                &request.params,
            )
        };
        if result.is_ok() {
            if let Some(path) = path {
                // Storage writes are persisted eagerly so a crash cannot lose
                // committed API calls.
                let _ = save_storage_to(&path, &extension.storage);
            }
        }
        // An injected script shares the tab and alarm handles with this host,
        // so their snapshots must not overwrite fresher state.
        if !scripting_call {
            *extension.alarms.borrow_mut() = std::mem::take(&mut context.alarms);
            *self.tabs.borrow_mut() = std::mem::take(&mut context.tabs);
        }
        for message in std::mem::take(&mut context.messages) {
            self.messages.borrow_mut().push_with_request(
                extension.id.clone(),
                message.target,
                message.message,
                message.request_id,
            );
        }
        for action in std::mem::take(&mut context.port_actions) {
            let mut bus = self.messages.borrow_mut();
            match action {
                crate::api::PortAction::Connect {
                    port_id,
                    name,
                    target,
                } => {
                    bus.connect(&extension.id, &port_id, &name, target);
                }
                crate::api::PortAction::Post { port_id, message } => {
                    bus.post(&extension.id, &port_id, message);
                }
                crate::api::PortAction::Disconnect { port_id } => {
                    bus.disconnect(&extension.id, &port_id);
                }
            }
        }
        match result {
            Ok(result) => ExtensionResponse::ok(result),
            Err(error) => ExtensionResponse::error(error.to_string()),
        }
    }

    /// Delivers every message and port event queued by the extensions and
    /// returns the number of script evaluations that succeeded.
    ///
    /// Delivery broadcasts to every loaded extension's service worker
    /// (including the sender) because Vantheor cannot yet distinguish the
    /// sending context; a directed message only reaches the named extension.
    /// A `sendMessage` carrying a request id has its listener response sent
    /// back through `__vheMessageResponse` so the sender's callback or promise
    /// settles. Listener errors are ignored so one broken extension cannot
    /// block the bus.
    pub fn pump_messages(&mut self) -> usize {
        let mut delivered = 0;
        // Dispatching a message can queue new port events (and vice versa), so
        // keep pumping until the bus is quiet or a runaway guard trips.
        for _ in 0..1024 {
            let queued: Vec<QueuedMessage> = self.messages.borrow_mut().drain();
            let port_events = self.messages.borrow_mut().drain_port_events();
            if queued.is_empty() && port_events.is_empty() {
                break;
            }
            for entry in queued {
                let recipients = self.recipients(entry.target.as_deref());
                let mut response = vhe_js::Value::Undefined;
                for id in recipients {
                    let source = format!(
                        "__vheDispatchMessage({}, \"{}\");",
                        js_literal(&entry.message),
                        escape_js_string(&entry.sender_id)
                    );
                    if let Ok(value) =
                        self.eval_value(&id, ExecutionContext::ServiceWorker, &source)
                    {
                        delivered += 1;
                        if !matches!(value, vhe_js::Value::Undefined) {
                            response = value;
                        }
                    }
                }
                if let Some(request_id) = entry.request_id {
                    let literal = match crate::script::js_to_json(&response) {
                        Ok(json) => js_literal(&json),
                        Err(_) => "null".to_owned(),
                    };
                    let source = format!(
                        "__vheMessageResponse(\"{}\", {});",
                        escape_js_string(&request_id),
                        literal
                    );
                    let _ =
                        self.eval_value(&entry.sender_id, ExecutionContext::ServiceWorker, &source);
                }
            }
            for event in port_events {
                match event {
                    crate::messaging::QueuedPortEvent::Connect {
                        sender_id,
                        target,
                        port_id,
                        name,
                    } => {
                        let source = format!(
                            "__vheDispatchConnect(\"{}\", \"{}\", \"{}\");",
                            escape_js_string(&port_id),
                            escape_js_string(&name),
                            escape_js_string(&sender_id)
                        );
                        for id in self.recipients(target.as_deref()) {
                            if self
                                .eval_value(&id, ExecutionContext::ServiceWorker, &source)
                                .is_ok()
                            {
                                delivered += 1;
                            }
                        }
                    }
                    crate::messaging::QueuedPortEvent::Message {
                        target,
                        port_id,
                        message,
                    } => {
                        let source = format!(
                            "__vheDispatchPortMessage(\"{}\", {});",
                            escape_js_string(&port_id),
                            js_literal(&message)
                        );
                        for id in self.recipients(target.as_deref()) {
                            if self
                                .eval_value(&id, ExecutionContext::ServiceWorker, &source)
                                .is_ok()
                            {
                                delivered += 1;
                            }
                        }
                    }
                    crate::messaging::QueuedPortEvent::Disconnect { target, port_id } => {
                        let source = format!(
                            "__vheDispatchPortDisconnect(\"{}\");",
                            escape_js_string(&port_id)
                        );
                        for id in self.recipients(target.as_deref()) {
                            if self
                                .eval_value(&id, ExecutionContext::ServiceWorker, &source)
                                .is_ok()
                            {
                                delivered += 1;
                            }
                        }
                    }
                }
            }
        }
        delivered
    }

    fn recipients(&self, target: Option<&str>) -> Vec<String> {
        self.extensions
            .iter()
            .filter(|extension| match target {
                Some(target) => extension.id == target,
                None => true,
            })
            .map(|extension| extension.id.clone())
            .collect()
    }

    /// Evaluates `source` and returns its completion value without touching
    /// captured console output. Used to read listener responses.
    fn eval_value(
        &mut self,
        extension_id: &str,
        context: ExecutionContext,
        source: &str,
    ) -> Result<vhe_js::Value, ScriptError> {
        let Some(extension) = self
            .extensions
            .iter_mut()
            .find(|extension| extension.id == extension_id)
        else {
            return Err(ScriptError::UnknownExtension(extension_id.to_owned()));
        };
        let engine = extension.engine(context);
        engine.take_output();
        engine.eval(source).map_err(ScriptError::Js)
    }

    /// Number of messages waiting to be delivered by [`Self::pump_messages`].
    pub fn pending_messages(&self) -> usize {
        self.messages.borrow().len()
    }

    /// Number of connect/message/disconnect port events waiting for delivery.
    pub fn pending_port_events(&self) -> usize {
        self.messages.borrow().pending_port_events()
    }

    /// Number of live `runtime.connect` port connections.
    pub fn port_count(&self) -> usize {
        self.messages.borrow().port_count()
    }

    /// Removes every alarm due at `now_ms` and returns them.
    ///
    /// Due alarms are delivered to the owning service worker through the
    /// optional global `__vheAlarm(name)` handler. Delivery failures are
    /// ignored so a broken extension cannot prevent other extensions from
    /// receiving their alarms, and the returned list is authoritative for the
    /// host regardless of handler behaviour.
    pub fn tick_alarms(&mut self, now_ms: u64) -> Vec<Alarm> {
        let mut due = Vec::new();
        let mut deliveries = Vec::new();
        for extension in &mut self.extensions {
            let mut alarms = extension.alarms.borrow_mut();
            let mut index = 0;
            while index < alarms.len() {
                if alarms[index].scheduled_time_ms <= now_ms {
                    let alarm = alarms.remove(index);
                    deliveries.push((extension.id.clone(), alarm.name.clone()));
                    due.push(alarm);
                } else {
                    index += 1;
                }
            }
        }
        for (extension_id, alarm_name) in deliveries {
            let source = format!(
                "if (typeof __vheAlarm == 'function') {{ __vheAlarm(\"{}\"); }}",
                escape_js_string(&alarm_name)
            );
            let _ = self.run_script(&extension_id, ExecutionContext::ServiceWorker, &source);
        }
        due
    }

    /// Runs `source` in the extension's isolated engine for `context`.
    pub fn run_script(
        &mut self,
        extension_id: &str,
        context: ExecutionContext,
        source: &str,
    ) -> Result<ScriptOutcome, ScriptError> {
        self.eval_script(extension_id, context, source, None)
    }

    /// Runs `source` with `document` bound as the script's `document` global.
    /// Used for content scripts, which operate on the page DOM.
    pub fn run_script_with_document(
        &mut self,
        extension_id: &str,
        context: ExecutionContext,
        source: &str,
        document: Rc<RefCell<vhe_html::Document>>,
    ) -> Result<ScriptOutcome, ScriptError> {
        self.eval_script(extension_id, context, source, Some(document))
    }

    fn eval_script(
        &mut self,
        extension_id: &str,
        context: ExecutionContext,
        source: &str,
        document: Option<Rc<RefCell<vhe_html::Document>>>,
    ) -> Result<ScriptOutcome, ScriptError> {
        let Some(extension) = self
            .extensions
            .iter_mut()
            .find(|extension| extension.id == extension_id)
        else {
            return Err(ScriptError::UnknownExtension(extension_id.to_owned()));
        };
        let engine = extension.engine(context);
        if let Some(document) = document {
            engine.attach_document(document);
        }
        engine.take_output();
        let value = engine.eval(source).map_err(ScriptError::Js)?;
        Ok(ScriptOutcome {
            output: engine.take_output(),
            result: value.to_js_string(),
        })
    }

    pub fn handle_request_json(&mut self, request_json: &str) -> String {
        match ExtensionRequest::from_json(request_json) {
            Ok(request) => self.handle_request(&request).to_json(),
            Err(message) => ExtensionResponse::error(message).to_json(),
        }
    }

    /// Reports whether the background service worker engine is alive.
    pub fn service_worker_running(&self, id: &str) -> bool {
        self.get(id)
            .map(|extension| extension.service_worker_running)
            .unwrap_or(false)
    }

    /// Starts (or restarts) the background service worker by executing its
    /// `background.service_worker` file. Returns `false` when the extension has
    /// no background worker or has no package root to read it from.
    ///
    /// Re-running the file is the wake-up semantics: a suspended worker loses
    /// its globals, so waking re-registers listeners exactly like Chrome.
    pub fn start_service_worker(&mut self, id: &str) -> Result<bool, ScriptError> {
        let source = {
            let Some(extension) = self.get(id) else {
                return Err(ScriptError::UnknownExtension(id.to_owned()));
            };
            match extension.background_source() {
                Some(_) if extension.manifest.background_type == BackgroundType::Module => {
                    let root = extension
                        .package_root
                        .clone()
                        .expect("background_source requires a package root");
                    let worker = extension
                        .manifest
                        .background_service_worker
                        .clone()
                        .expect("background_source requires a worker file");
                    crate::module::bundle(&root, &worker).map_err(ScriptError::Io)?
                }
                Some(path) => std::fs::read_to_string(&path)
                    .map_err(|error| ScriptError::Io(error.to_string()))?,
                None => return Ok(false),
            }
        };
        if let Some(extension) = self.extensions.iter_mut().find(|item| item.id == id) {
            extension.reset_engine(ExecutionContext::ServiceWorker);
            extension.service_worker_running = false;
        }
        self.eval_script(id, ExecutionContext::ServiceWorker, &source, None)?;
        if let Some(extension) = self.extensions.iter_mut().find(|item| item.id == id) {
            extension.service_worker_running = true;
        }
        Ok(true)
    }

    /// Starts the service worker and dispatches `runtime.onInstalled` with the
    /// supplied reason (`install`, `update`, ...).
    pub fn install_extension(&mut self, id: &str, reason: &str) -> Result<bool, ScriptError> {
        if !self.start_service_worker(id)? {
            return Ok(false);
        }
        let details = format!("{{ reason: \"{}\" }}", escape_js_string(reason));
        self.dispatch_lifecycle(id, "onInstalled", &details)?;
        Ok(true)
    }

    /// Starts the service worker and dispatches `runtime.onStartup`.
    pub fn startup_extension(&mut self, id: &str) -> Result<bool, ScriptError> {
        if !self.start_service_worker(id)? {
            return Ok(false);
        }
        self.dispatch_lifecycle(id, "onStartup", "{}")?;
        Ok(true)
    }

    /// Dispatches one lifecycle event (`onInstalled`, `onStartup`,
    /// `onSuspend`) to the listeners registered in the worker engine.
    pub fn dispatch_lifecycle(
        &mut self,
        id: &str,
        event: &str,
        details_js: &str,
    ) -> Result<(), ScriptError> {
        let source = format!(
            "__vheDispatchLifecycle(\"{}\", {});",
            escape_js_string(event),
            details_js
        );
        self.eval_script(id, ExecutionContext::ServiceWorker, &source, None)?;
        Ok(())
    }

    /// Dispatches `runtime.onSuspend`, then drops the worker engine. Returns
    /// `false` when the worker was not running.
    pub fn suspend_service_worker(&mut self, id: &str) -> Result<bool, ScriptError> {
        if !self.service_worker_running(id) {
            return Ok(false);
        }
        // A throwing suspend handler must not prevent the worker from dying.
        let _ = self.dispatch_lifecycle(id, "onSuspend", "{}");
        if let Some(extension) = self.extensions.iter_mut().find(|item| item.id == id) {
            extension.reset_engine(ExecutionContext::ServiceWorker);
            extension.service_worker_running = false;
        }
        Ok(true)
    }

    /// Starts every background worker and dispatches `onStartup`, mirroring a
    /// browser launch. Returns the number of workers started.
    pub fn startup_all_service_workers(&mut self) -> usize {
        let ids: Vec<String> = self
            .extensions
            .iter()
            .filter(|extension| extension.manifest.background_service_worker.is_some())
            .map(|extension| extension.id.clone())
            .collect();
        let mut started = 0;
        for id in ids {
            if self.startup_extension(&id).unwrap_or(false) {
                started += 1;
            }
        }
        started
    }

    /// Runs every content script matching `url` whose `run_at` equals
    /// `run_at`, reading its `js` files from the extension package root.
    ///
    /// Extensions loaded from raw manifest bytes have no package root, so they
    /// are skipped. Every `js` path is validated before it is read, and the
    /// combined bundle is capped at [`MAX_CONTENT_SCRIPT_BYTES`]. Returns the
    /// number of extensions injected.
    pub fn inject_content_scripts(
        &mut self,
        url: &str,
        run_at: RunAt,
        document: Rc<RefCell<vhe_html::Document>>,
    ) -> usize {
        let matching: Vec<(String, ContentScript)> = self
            .matching_content_scripts(url)
            .into_iter()
            .filter(|(_, script)| script.run_at == run_at)
            .collect();
        let mut injected = 0;
        for (extension_id, script) in matching {
            if script.js.is_empty() {
                continue;
            }
            let Some(root) = self
                .get(&extension_id)
                .and_then(|extension| extension.package_root.clone())
            else {
                continue;
            };
            let mut source = String::new();
            let mut readable = true;
            for file in &script.js {
                match read_script_relative(&root, file) {
                    Ok(text) if source.len() + text.len() <= MAX_CONTENT_SCRIPT_BYTES => {
                        source.push_str(&text);
                        source.push('\n');
                    }
                    _ => {
                        readable = false;
                        break;
                    }
                }
            }
            if !readable {
                continue;
            }
            if self
                .run_script_with_document(
                    &extension_id,
                    ExecutionContext::ContentScript,
                    &source,
                    Rc::clone(&document),
                )
                .is_ok()
            {
                injected += 1;
            }
        }
        injected
    }

    /// Content scripts whose match patterns and host permissions both allow
    /// `url`. This is the gate before a script is injected into a page.
    pub fn matching_content_scripts(&self, url: &str) -> Vec<(String, ContentScript)> {
        let mut matches = Vec::new();
        for extension in &self.extensions {
            if !extension.permissions.can_access_url(url) {
                continue;
            }
            for script in &extension.manifest.content_scripts {
                let allowed = script.matches.iter().any(|pattern| {
                    HostPattern::parse(pattern)
                        .map(|pattern| pattern.matches(url))
                        .unwrap_or(false)
                });
                if allowed {
                    matches.push((extension.id.clone(), script.clone()));
                }
            }
        }
        matches
    }
}

fn save_storage_to(path: &Path, storage: &Rc<RefCell<ExtensionStorage>>) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    storage.borrow().save(path)
}

/// Upper bound on the combined content-script bundle injected into one page.
const MAX_CONTENT_SCRIPT_BYTES: usize = 4 * 1024 * 1024;

/// Reads `relative` below `root`, rejecting absolute paths, backslashes,
/// empty/`.`/`..` segments and non-UTF-8 files. This keeps a manifest from
/// reaching outside its own package directory.
fn read_script_relative(root: &Path, relative: &str) -> Result<String, String> {
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.contains('\\')
        || relative.contains(':')
        || relative
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(format!("unsafe script path: {relative}"));
    }
    let mut path = root.to_path_buf();
    for segment in relative.split('/') {
        path.push(segment);
    }
    let bytes =
        std::fs::read(&path).map_err(|error| format!("failed to read {relative}: {error}"))?;
    String::from_utf8(bytes).map_err(|_| format!("{relative} is not valid UTF-8"))
}

/// Renders a JSON value as a JavaScript literal safe to embed in source.
///
/// `to_json` already escapes quotes, control characters and backslashes; the
/// two line-separator code points are only special inside JS string literals
/// but escaping them unconditionally keeps the literal valid everywhere.
fn js_literal(value: &crate::json::Value) -> String {
    value
        .to_json()
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Escapes `value` for use inside a double-quoted JavaScript string literal.
fn escape_js_string(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => output.push_str("\\\\"),
            '"' => output.push_str("\\\""),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            _ => output.push(character),
        }
    }
    output
}

/// Restrict an extension id to a safe directory name.
fn storage_directory_name(id: &str) -> String {
    id.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

/// Permission sets are scoped per execution context; a content script never
/// inherits the service worker's privileges automatically. This helper records
/// the (currently identical) grant so callers do not assume otherwise.
pub fn context_permissions(manifest: &Manifest, _context: ExecutionContext) -> PermissionSet {
    manifest
        .permission_set()
        .unwrap_or_else(|_| PermissionSet::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    const MANIFEST: &str = r#"{
        "manifest_version": 3,
        "name": "hello-vantheor",
        "version": "1.0.0",
        "permissions": ["storage"],
        "host_permissions": ["https://*.example.com/*"],
        "content_scripts": [
            { "matches": ["https://*.example.com/*"], "js": ["content.js"] }
        ]
    }"#;

    const MANIFEST_FULL: &str = r#"{
        "manifest_version": 3,
        "name": "full-api",
        "version": "1.0.0",
        "permissions": ["storage", "tabs", "alarms"],
        "background": { "service_worker": "background.js" }
    }"#;

    #[test]
    fn loads_and_dispatches_requests() {
        let mut host = ExtensionHost::new();
        let id = host.load(MANIFEST.as_bytes()).unwrap();
        assert_eq!(host.extension_count(), 1);

        let set = parse(r#"{"greeting":"hi"}"#).unwrap();
        let request = ExtensionRequest::new(id.clone(), "storage.local.set", set);
        let response = host.handle_request(&request);
        assert!(response.ok, "response was {:?}", response);

        let get = ExtensionRequest::new(
            id.clone(),
            "storage.local.get",
            parse(r#"{"keys":"greeting"}"#).unwrap(),
        );
        let response = host.handle_request(&get);
        assert_eq!(
            response
                .result
                .as_ref()
                .and_then(|value| value.get("greeting"))
                .and_then(|v| v.as_str()),
            Some("hi")
        );
        assert_eq!(host.storage(&id).unwrap().len(), 1);
    }

    #[test]
    fn rejects_requests_for_unknown_extensions() {
        let mut host = ExtensionHost::new();
        let request =
            ExtensionRequest::new("missing", "storage.local.get", crate::json::Value::Null);
        let response = host.handle_request(&request);
        assert!(!response.ok);
        assert!(response.error.unwrap().contains("unknown extension"));
    }

    #[test]
    fn content_scripts_respect_host_permissions() {
        let mut host = ExtensionHost::new();
        host.load(MANIFEST.as_bytes()).unwrap();
        let allowed = host.matching_content_scripts("https://app.example.com/page");
        let denied = host.matching_content_scripts("https://other.test/page");
        assert_eq!(allowed.len(), 1);
        assert_eq!(allowed[0].1.js, vec!["content.js".to_owned()]);
        assert!(denied.is_empty());
    }

    #[test]
    fn service_worker_scripts_reach_chrome_storage() {
        let mut host = ExtensionHost::new();
        let id = host.load(MANIFEST.as_bytes()).unwrap();
        let outcome = host
            .run_script(
                &id,
                ExecutionContext::ServiceWorker,
                "chrome.storage.local.set({ greeting: 'hi', count: 2 });\
                 var stored = null;\
                 chrome.storage.local.get('greeting', function (items) { stored = items; });\
                 console.log(stored.greeting);\
                 stored.greeting;",
            )
            .unwrap();
        assert_eq!(outcome.output, "hi\n");
        assert_eq!(outcome.result, "hi");
        assert_eq!(host.storage(&id).unwrap().len(), 2);
    }

    #[test]
    fn storage_get_returns_a_promise_when_no_callback_is_given() {
        let mut host = ExtensionHost::new();
        let id = host.load(MANIFEST.as_bytes()).unwrap();
        host.run_script(
            &id,
            ExecutionContext::ServiceWorker,
            "chrome.storage.local.set({ greeting: 'hello' });",
        )
        .unwrap();
        host.run_script(
            &id,
            ExecutionContext::ServiceWorker,
            "var resolved = null;\
             chrome.storage.local.get('greeting').then(function (items) { resolved = items.greeting; });",
        )
        .unwrap();
        // The engine drains the promise microtask before eval returns.
        let outcome = host
            .run_script(&id, ExecutionContext::ServiceWorker, "resolved;")
            .unwrap();
        assert_eq!(outcome.result, "hello");
    }

    #[test]
    fn contexts_do_not_share_globals() {
        let mut host = ExtensionHost::new();
        let id = host.load(MANIFEST.as_bytes()).unwrap();
        host.run_script(&id, ExecutionContext::ServiceWorker, "var shared = 1;")
            .unwrap();
        let outcome = host
            .run_script(&id, ExecutionContext::ContentScript, "typeof shared;")
            .unwrap();
        assert_eq!(outcome.result, "undefined");
    }

    #[test]
    fn content_scripts_mutate_the_page_dom() {
        let mut host = ExtensionHost::new();
        let id = host.load(MANIFEST.as_bytes()).unwrap();
        let document = Rc::new(RefCell::new(vhe_html::parse(
            "<html><body><div id=\"app\"></div></body></html>",
        )));
        host.run_script_with_document(
            &id,
            ExecutionContext::ContentScript,
            "document.getElementById('app').textContent = 'injected';",
            Rc::clone(&document),
        )
        .unwrap();
        let node = document.borrow().get_element_by_id("app").unwrap();
        assert_eq!(document.borrow().text_content(node), "injected");
    }

    #[test]
    fn scripts_without_permission_are_denied() {
        const NO_STORAGE: &str = r#"{
            "manifest_version": 3,
            "name": "no-storage",
            "version": "1.0.0"
        }"#;
        let mut host = ExtensionHost::new();
        let id = host.load(NO_STORAGE.as_bytes()).unwrap();
        let error = host
            .run_script(
                &id,
                ExecutionContext::ContentScript,
                "chrome.storage.local.get('x', function () {});",
            )
            .unwrap_err();
        assert!(error.to_string().contains("permission denied"));
    }

    #[test]
    fn profile_persists_script_writes_across_hosts() {
        let root = std::env::temp_dir().join(format!(
            "vhe-ext-profile-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut host = ExtensionHost::with_profile(&root);
        let id = host.load(MANIFEST.as_bytes()).unwrap();
        host.run_script(
            &id,
            ExecutionContext::ServiceWorker,
            "chrome.storage.local.set({ persisted: 7 });",
        )
        .unwrap();
        drop(host);

        let mut host = ExtensionHost::with_profile(&root);
        let id = host.load(MANIFEST.as_bytes()).unwrap();
        let stored = host.storage(&id).unwrap();
        assert_eq!(
            stored.get("persisted").and_then(|value| value.as_number()),
            Some(7.0)
        );
        drop(stored);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn runtime_identity_is_visible_to_scripts() {
        let mut host = ExtensionHost::new();
        let id = host.load(MANIFEST_FULL.as_bytes()).unwrap();

        let outcome = host
            .run_script(&id, ExecutionContext::ServiceWorker, "chrome.runtime.id;")
            .unwrap();
        assert_eq!(outcome.result, id);

        let outcome = host
            .run_script(
                &id,
                ExecutionContext::ServiceWorker,
                "chrome.runtime.getURL('/pages/app.html');",
            )
            .unwrap();
        assert_eq!(
            outcome.result,
            format!("chrome-extension://{id}/pages/app.html")
        );

        let outcome = host
            .run_script(
                &id,
                ExecutionContext::ServiceWorker,
                "chrome.runtime.getManifest();",
            )
            .unwrap();
        assert!(outcome.result.contains("\"name\":\"full-api\""));
        assert!(outcome.result.contains("\"version\":\"1.0.0\""));
    }

    #[test]
    fn scripts_operate_on_host_tabs() {
        let mut host = ExtensionHost::new();
        let id = host.load(MANIFEST_FULL.as_bytes()).unwrap();
        host.set_tabs(vec![TabInfo {
            id: 1,
            url: "https://first.example/".to_owned(),
            title: "First".to_owned(),
            active: true,
        }]);

        let outcome = host
            .run_script(
                &id,
                ExecutionContext::ServiceWorker,
                "var count = 0;\
                 chrome.tabs.query({}, function (tabs) { count = tabs.length; });\
                 count;",
            )
            .unwrap();
        assert_eq!(outcome.result, "1");

        let outcome = host
            .run_script(
                &id,
                ExecutionContext::ServiceWorker,
                "var created = 0;\
                 chrome.tabs.create({ url: 'https://created.example/' }, function (tab) { created = tab.id; });\
                 created;",
            )
            .unwrap();
        assert_eq!(outcome.result, "2");
        assert_eq!(host.tabs().len(), 2);
        assert_eq!(host.tabs()[1].url, "https://created.example/");
        assert!(host.tabs()[1].active);
        assert!(!host.tabs()[0].active);

        host.run_script(
            &id,
            ExecutionContext::ServiceWorker,
            "chrome.tabs.update(2, { url: 'https://updated.example/' });",
        )
        .unwrap();
        assert_eq!(host.tabs()[1].url, "https://updated.example/");

        host.run_script(
            &id,
            ExecutionContext::ServiceWorker,
            "chrome.tabs.remove(2);",
        )
        .unwrap();
        assert_eq!(host.tabs().len(), 1);

        let error = host
            .run_script(
                &id,
                ExecutionContext::ServiceWorker,
                "chrome.tabs.remove(99, function () {});",
            )
            .unwrap_err();
        assert!(error.to_string().contains("no tab with id 99"));
    }

    #[test]
    fn alarms_are_scheduled_and_ticked() {
        let mut host = ExtensionHost::new();
        let id = host.load(MANIFEST_FULL.as_bytes()).unwrap();
        host.set_now_ms(1_000);

        host.run_script(
            &id,
            ExecutionContext::ServiceWorker,
            "chrome.alarms.create('refresh', { delayInMinutes: 1 });",
        )
        .unwrap();
        assert_eq!(host.alarms(&id).len(), 1);
        assert_eq!(host.alarms(&id)[0].scheduled_time_ms, 61_000);

        let outcome = host
            .run_script(
                &id,
                ExecutionContext::ServiceWorker,
                "var scheduled = 0;\
                 chrome.alarms.getAll(function (alarms) { scheduled = alarms[0].scheduledTime; });\
                 scheduled;",
            )
            .unwrap();
        assert_eq!(outcome.result, "61000");

        let outcome = host
            .run_script(
                &id,
                ExecutionContext::ServiceWorker,
                "var removed = null;\
                 chrome.alarms.clear('refresh', function (result) { removed = result; });\
                 removed;",
            )
            .unwrap();
        assert_eq!(outcome.result, "true");
        assert!(host.alarms(&id).is_empty());

        host.run_script(
            &id,
            ExecutionContext::ServiceWorker,
            "chrome.alarms.create('wake', { delayInMinutes: 1 });",
        )
        .unwrap();
        let due = host.tick_alarms(61_000);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].name, "wake");
        assert_eq!(due[0].scheduled_time_ms, 61_000);
        assert!(host.alarms(&id).is_empty());
        assert!(host.tick_alarms(61_000).is_empty());
    }

    #[test]
    fn due_alarms_reach_the_service_worker_handler() {
        let mut host = ExtensionHost::new();
        let id = host.load(MANIFEST_FULL.as_bytes()).unwrap();
        host.set_now_ms(1_000);

        host.run_script(
            &id,
            ExecutionContext::ServiceWorker,
            "var __vheAlarm = function (name) { chrome.storage.local.set({ lastAlarm: name }); };",
        )
        .unwrap();
        host.run_script(
            &id,
            ExecutionContext::ServiceWorker,
            "chrome.alarms.create('wake', { delayInMinutes: 1 });",
        )
        .unwrap();

        let due = host.tick_alarms(61_000);
        assert_eq!(due.len(), 1);
        assert_eq!(
            host.storage(&id)
                .unwrap()
                .get("lastAlarm")
                .and_then(|value| value.as_str()),
            Some("wake")
        );
        assert!(host.alarms(&id).is_empty());
    }

    #[test]
    fn request_dispatch_updates_host_tab_state() {
        let mut host = ExtensionHost::new();
        let id = host.load(MANIFEST_FULL.as_bytes()).unwrap();

        let create = ExtensionRequest::new(
            id.clone(),
            "tabs.create",
            parse(r#"{"url":"https://request.example/"}"#).unwrap(),
        );
        let response = host.handle_request(&create);
        assert!(response.ok, "response was {:?}", response);
        assert_eq!(host.tabs().len(), 1);
        assert_eq!(host.tabs()[0].url, "https://request.example/");
    }

    #[test]
    fn callbacks_receive_results_synchronously() {
        let mut host = ExtensionHost::new();
        let id = host.load(MANIFEST_FULL.as_bytes()).unwrap();
        host.set_now_ms(1_000);
        host.set_tabs(vec![TabInfo {
            id: 1,
            url: "https://one.example/".to_owned(),
            title: "One".to_owned(),
            active: true,
        }]);

        let outcome = host
            .run_script(
                &id,
                ExecutionContext::ServiceWorker,
                "var seen = 0;\
                 chrome.storage.local.set({ count: 3 }, function () { seen = seen + 1; });\
                 chrome.storage.local.get('count', function (items) { seen = seen + items.count; });\
                 chrome.tabs.query({}, function (tabs) { seen = seen + tabs.length; });\
                 chrome.alarms.create('tick', { delayInMinutes: 1 }, function () {});\
                 chrome.alarms.getAll(function (alarms) { seen = seen + alarms.length; });\
                 seen;",
            )
            .unwrap();
        assert_eq!(outcome.result, "6");

        let outcome = host
            .run_script(
                &id,
                ExecutionContext::ServiceWorker,
                "var cleared = null;\
                 chrome.alarms.clearAll(function (result) { cleared = result; });\
                 cleared;",
            )
            .unwrap();
        assert_eq!(outcome.result, "true");
    }

    #[test]
    fn messages_reach_listeners_after_pump() {
        const RECEIVER: &str = r#"{
            "manifest_version": 3,
            "name": "receiver-vantheor",
            "version": "1.0.0",
            "permissions": ["storage"],
            "background": { "service_worker": "background.js" }
        }"#;
        let mut host = ExtensionHost::new();
        let sender = host.load(MANIFEST.as_bytes()).unwrap();
        let receiver = host.load(RECEIVER.as_bytes()).unwrap();
        host.run_script(
            &receiver,
            ExecutionContext::ServiceWorker,
            "chrome.runtime.onMessage.addListener(function (message, sender, sendResponse) {\
               chrome.storage.local.set({ got: message.payload, from: sender.id });\
               sendResponse('ack');\
             });",
        )
        .unwrap();

        let outcome = host
            .run_script(
                &sender,
                ExecutionContext::ServiceWorker,
                "var reply = null;\
                 chrome.runtime.sendMessage({ payload: 'hello' }, function (value) { reply = value; });",
            )
            .unwrap();
        assert_eq!(outcome.result, "null");
        assert_eq!(host.pending_messages(), 1);

        // Both loaded extensions receive the broadcast: the sender has no
        // listener, so only the receiver records the message.
        assert_eq!(host.pump_messages(), 2);
        assert_eq!(host.pending_messages(), 0);
        let cancelled = host
            .run_script(&sender, ExecutionContext::ServiceWorker, "reply;")
            .unwrap();
        assert_eq!(cancelled.result, "ack");
        let stored = host.storage(&receiver).unwrap();
        assert_eq!(
            stored.get("got").and_then(|value| value.as_str()),
            Some("hello")
        );
        assert_eq!(
            stored.get("from").and_then(|value| value.as_str()),
            Some(sender.as_str())
        );
        drop(stored);

        // A listener removed at runtime stops receiving messages.
        host.run_script(
            &receiver,
            ExecutionContext::ServiceWorker,
            "var listener = function () { chrome.storage.local.set({ leaked: true }); };\
             chrome.runtime.onMessage.addListener(listener);\
             chrome.runtime.onMessage.removeListener(listener);",
        )
        .unwrap();
        host.run_script(
            &sender,
            ExecutionContext::ServiceWorker,
            "chrome.runtime.sendMessage({ payload: 'again' });",
        )
        .unwrap();
        assert_eq!(host.pump_messages(), 2);
        let stored = host.storage(&receiver).unwrap();
        assert!(stored.get("leaked").is_none());
    }

    #[test]
    fn directed_messages_skip_other_extensions() {
        const RECEIVER_A: &str = r#"{
            "manifest_version": 3,
            "name": "receiver-a-vantheor",
            "version": "1.0.0",
            "permissions": ["storage"],
            "background": { "service_worker": "background.js" }
        }"#;
        const RECEIVER_B: &str = r#"{
            "manifest_version": 3,
            "name": "receiver-b-vantheor",
            "version": "1.0.0",
            "permissions": ["storage"],
            "background": { "service_worker": "background.js" }
        }"#;
        let mut host = ExtensionHost::new();
        let sender = host.load(MANIFEST.as_bytes()).unwrap();
        let receiver_a = host.load(RECEIVER_A.as_bytes()).unwrap();
        let receiver_b = host.load(RECEIVER_B.as_bytes()).unwrap();
        host.run_script(
            &receiver_a,
            ExecutionContext::ServiceWorker,
            "chrome.runtime.onMessage.addListener(function (message) {\
               chrome.storage.local.set({ a: message.payload });\
             });",
        )
        .unwrap();
        host.run_script(
            &receiver_b,
            ExecutionContext::ServiceWorker,
            "chrome.runtime.onMessage.addListener(function (message) {\
               chrome.storage.local.set({ b: message.payload });\
             });",
        )
        .unwrap();

        let request = ExtensionRequest::new(
            sender.clone(),
            "runtime.sendMessage",
            parse(&format!(
                r#"{{"extensionId":"{receiver_a}","message":{{"payload":"only-a"}}}}"#
            ))
            .unwrap(),
        );
        assert!(host.handle_request(&request).ok);
        assert_eq!(host.pump_messages(), 1);
        assert_eq!(
            host.storage(&receiver_a)
                .unwrap()
                .get("a")
                .and_then(|value| value.as_str()),
            Some("only-a")
        );
        assert!(host.storage(&receiver_b).unwrap().get("b").is_none());
    }

    const SCRIPTING_MANIFEST: &str = r#"{
        "manifest_version": 3,
        "name": "script-injector",
        "version": "1.0.0",
        "permissions": ["scripting"],
        "host_permissions": ["https://app.example.com/*"],
        "background": { "service_worker": "background.js" }
    }"#;

    fn scripting_package(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "vhe-ext-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("manifest.json"), SCRIPTING_MANIFEST).unwrap();
        std::fs::write(root.join("background.js"), "").unwrap();
        std::fs::write(
            root.join("inject.js"),
            "document.getElementById('app').textContent = 'injected'; 'done';",
        )
        .unwrap();
        root
    }

    #[test]
    fn scripting_execute_script_runs_on_tab_document() {
        let root = scripting_package("scripting");
        let document = Rc::new(RefCell::new(vhe_html::parse(
            "<html><body><div id=\"app\">before</div></body></html>",
        )));
        let mut host = ExtensionHost::new();
        let id = host.load_from_dir(&root).unwrap();
        assert_eq!(host.get(&id).unwrap().package_root(), Some(root.as_path()));
        host.set_tabs(vec![TabInfo {
            id: 7,
            url: "https://app.example.com/page".to_owned(),
            title: "App".to_owned(),
            active: true,
        }]);
        host.set_scripting_documents(Rc::new(RefCell::new(vec![(7, Rc::clone(&document))])));

        let outcome = host
            .run_script(
                &id,
                ExecutionContext::ServiceWorker,
                "var injected = null;\
                 chrome.scripting.executeScript(\
                   { target: { tabId: 7 }, files: ['inject.js'] },\
                   function (results) { injected = results[0].result; }\
                 );\
                 injected;",
            )
            .unwrap();
        assert_eq!(outcome.result, "done");
        let node = document.borrow().get_element_by_id("app").unwrap();
        assert_eq!(document.borrow().text_content(node), "injected");

        let error = host
            .run_script(
                &id,
                ExecutionContext::ServiceWorker,
                "chrome.scripting.executeScript({ target: { tabId: 7 }, files: ['../escape.js'] }, function () {});",
            )
            .unwrap_err();
        assert!(error.to_string().contains("unsafe script path"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn scripting_requires_host_permission_and_a_host() {
        let root = scripting_package("scripting-denied");
        let mut host = ExtensionHost::new();
        let id = host.load_from_dir(&root).unwrap();
        host.set_tabs(vec![TabInfo {
            id: 9,
            url: "https://other.test/page".to_owned(),
            title: "Other".to_owned(),
            active: true,
        }]);
        host.set_scripting_documents(Rc::new(RefCell::new(Vec::new())));
        let error = host
            .run_script(
                &id,
                ExecutionContext::ServiceWorker,
                "chrome.scripting.executeScript({ target: { tabId: 9 }, files: ['inject.js'] }, function () {});",
            )
            .unwrap_err();
        assert!(error.to_string().contains("permission denied"));

        // Without registered documents the host reports NotSupported instead
        // of pretending the injection ran.
        let mut bare = ExtensionHost::new();
        let bare_id = bare.load_from_dir(&root).unwrap();
        bare.set_tabs(vec![TabInfo {
            id: 7,
            url: "https://app.example.com/page".to_owned(),
            title: "App".to_owned(),
            active: true,
        }]);
        let error = bare
            .run_script(
                &bare_id,
                ExecutionContext::ServiceWorker,
                "chrome.scripting.executeScript({ target: { tabId: 7 }, files: ['inject.js'] }, function () {});",
            )
            .unwrap_err();
        assert!(error.to_string().contains("registered scripting host"));
        std::fs::remove_dir_all(&root).ok();
    }

    fn temp_package(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "vhe-ext-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        for (path, contents) in files {
            let target = root.join(path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(target, contents).unwrap();
        }
        root
    }

    #[test]
    fn runtime_connect_ports_carry_messages_both_ways() {
        const PORT_A: &str = r#"{
            "manifest_version": 3,
            "name": "port-a",
            "version": "1.0.0",
            "permissions": ["storage"]
        }"#;
        const PORT_B: &str = r#"{
            "manifest_version": 3,
            "name": "port-b",
            "version": "1.0.0",
            "permissions": ["storage"]
        }"#;
        let mut host = ExtensionHost::new();
        let a = host.load(PORT_A.as_bytes()).unwrap();
        let b = host.load(PORT_B.as_bytes()).unwrap();

        host.run_script(
            &b,
            ExecutionContext::ServiceWorker,
            "chrome.runtime.onConnect.addListener(function (port) {\
               port.onMessage.addListener(function (message) {\
                 chrome.storage.local.set({ got: message });\
                 port.postMessage('pong');\
               });\
               port.onDisconnect.addListener(function () {\
                 chrome.storage.local.set({ disconnected: true });\
               });\
             });",
        )
        .unwrap();

        let open = format!(
            "var got = null;\
             var port = chrome.runtime.connect({{ name: 'sync', extensionId: '{b}' }});\
             port.onMessage.addListener(function (message) {{ got = message; }});\
             port.postMessage('ping');"
        );
        host.run_script(&a, ExecutionContext::ServiceWorker, &open)
            .unwrap();
        assert_eq!(host.pending_port_events(), 2);
        host.pump_messages();
        assert_eq!(host.pending_port_events(), 0);

        let stored = host.storage(&b).unwrap();
        assert_eq!(
            stored.get("got").and_then(|value| value.as_str()),
            Some("ping")
        );
        drop(stored);

        let reply = host
            .run_script(&a, ExecutionContext::ServiceWorker, "got;")
            .unwrap();
        assert_eq!(reply.result, "pong");

        host.run_script(&a, ExecutionContext::ServiceWorker, "port.disconnect();")
            .unwrap();
        host.pump_messages();
        let stored = host.storage(&b).unwrap();
        assert_eq!(
            stored.get("disconnected").and_then(|value| value.as_bool()),
            Some(true)
        );
        assert_eq!(host.port_count(), 0);
    }

    #[test]
    fn service_worker_lifecycle_runs_install_startup_and_suspend() {
        let root = temp_package(
            "lifecycle",
            &[
                (
                    "manifest.json",
                    r#"{
                        "manifest_version": 3,
                        "name": "lifecycle",
                        "version": "1.0.0",
                        "permissions": ["storage"],
                        "background": { "service_worker": "background.js" }
                    }"#,
                ),
                (
                    "background.js",
                    "chrome.runtime.onInstalled.addListener(function (details) {\
                       chrome.storage.local.set({ installed: details.reason });\
                     });\
                     chrome.runtime.onStartup.addListener(function () {\
                       chrome.storage.local.set({ started: true });\
                     });\
                     chrome.runtime.onSuspend.addListener(function () {\
                       chrome.storage.local.set({ suspended: true });\
                     });",
                ),
            ],
        );
        let mut host = ExtensionHost::new();
        let id = host.load_from_dir(&root).unwrap();
        assert!(!host.service_worker_running(&id));

        assert!(host.install_extension(&id, "install").unwrap());
        assert!(host.service_worker_running(&id));
        assert_eq!(
            host.storage(&id)
                .unwrap()
                .get("installed")
                .and_then(|value| value.as_str()),
            Some("install")
        );

        assert!(host.startup_extension(&id).unwrap());
        assert_eq!(
            host.storage(&id)
                .unwrap()
                .get("started")
                .and_then(|value| value.as_bool()),
            Some(true)
        );

        assert!(host.suspend_service_worker(&id).unwrap());
        assert!(!host.service_worker_running(&id));
        assert_eq!(
            host.storage(&id)
                .unwrap()
                .get("suspended")
                .and_then(|value| value.as_bool()),
            Some(true)
        );

        // Waking re-runs the background file and restores the listeners.
        assert!(host.start_service_worker(&id).unwrap());
        assert!(host.service_worker_running(&id));
        assert!(host.suspend_service_worker(&id).unwrap());
        assert!(!host.service_worker_running(&id));
        assert!(!host.suspend_service_worker(&id).unwrap());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn module_service_worker_bundles_relative_imports() {
        let root = temp_package(
            "module-worker",
            &[
                (
                    "manifest.json",
                    r#"{
                        "manifest_version": 3,
                        "name": "module-worker",
                        "version": "1.0.0",
                        "permissions": ["storage"],
                        "background": { "service_worker": "background.js", "type": "module" }
                    }"#,
                ),
                (
                    "background.js",
                    "import { helper } from './lib/helper.js';\n\
                     import greet from './lib/greet.js';\n\
                     chrome.storage.local.set({ value: greet + helper() });",
                ),
                ("lib/helper.js", "export function helper() { return 'h'; }"),
                ("lib/greet.js", "export default 'g';"),
            ],
        );
        let mut host = ExtensionHost::new();
        let id = host.load_from_dir(&root).unwrap();
        assert_eq!(
            host.get(&id).unwrap().manifest.background_type,
            BackgroundType::Module
        );
        assert!(host.start_service_worker(&id).unwrap());
        assert_eq!(
            host.storage(&id)
                .unwrap()
                .get("value")
                .and_then(|value| value.as_str()),
            Some("gh")
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn content_scripts_run_at_controls_injection() {
        let root = temp_package(
            "run-at",
            &[
                (
                    "manifest.json",
                    r#"{
                        "manifest_version": 3,
                        "name": "run-at",
                        "version": "1.0.0",
                        "host_permissions": ["https://*.example.com/*"],
                        "content_scripts": [
                            { "matches": ["https://*.example.com/*"], "js": ["start.js"], "run_at": "document_start" },
                            { "matches": ["https://*.example.com/*"], "js": ["end.js"], "run_at": "document_end" }
                        ]
                    }"#,
                ),
                (
                    "start.js",
                    "document.getElementById('app').textContent = 'started';",
                ),
                (
                    "end.js",
                    "document.getElementById('app').textContent = 'ended';",
                ),
            ],
        );
        let mut host = ExtensionHost::new();
        host.load_from_dir(&root).unwrap();
        let document = Rc::new(RefCell::new(vhe_html::parse(
            "<html><body><div id=\"app\">before</div></body></html>",
        )));
        let url = "https://app.example.com/page";

        assert_eq!(
            host.inject_content_scripts(url, RunAt::DocumentIdle, Rc::clone(&document)),
            0
        );
        assert_eq!(
            host.inject_content_scripts(url, RunAt::DocumentStart, Rc::clone(&document)),
            1
        );
        let node = document.borrow().get_element_by_id("app").unwrap();
        assert_eq!(document.borrow().text_content(node), "started");

        assert_eq!(
            host.inject_content_scripts(url, RunAt::DocumentEnd, Rc::clone(&document)),
            1
        );
        let node = document.borrow().get_element_by_id("app").unwrap();
        assert_eq!(document.borrow().text_content(node), "ended");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn content_scripts_load_every_manifest_file_and_guard_paths() {
        let root = temp_package(
            "multi-file",
            &[
                (
                    "manifest.json",
                    r#"{
                        "manifest_version": 3,
                        "name": "multi-file",
                        "version": "1.0.0",
                        "host_permissions": ["https://*.example.com/*"],
                        "content_scripts": [
                            {
                                "matches": ["https://*.example.com/*"],
                                "js": ["lib/first.js", "second.js"],
                                "run_at": "document_end"
                            }
                        ]
                    }"#,
                ),
                (
                    "lib/first.js",
                    "document.getElementById('app').textContent = 'first';",
                ),
                (
                    "second.js",
                    "var node = document.getElementById('app'); node.textContent = node.textContent + '-second';",
                ),
            ],
        );
        let mut host = ExtensionHost::new();
        host.load_from_dir(&root).unwrap();
        let document = Rc::new(RefCell::new(vhe_html::parse(
            "<html><body><div id=\"app\">before</div></body></html>",
        )));
        assert_eq!(
            host.inject_content_scripts(
                "https://app.example.com/page",
                RunAt::DocumentEnd,
                Rc::clone(&document),
            ),
            1
        );
        let node = document.borrow().get_element_by_id("app").unwrap();
        assert_eq!(document.borrow().text_content(node), "first-second");
        std::fs::remove_dir_all(&root).ok();

        // A manifest `js` entry that escapes the package directory is rejected
        // instead of being read from the parent directory.
        let escaping = temp_package(
            "escaping",
            &[
                (
                    "manifest.json",
                    r#"{
                        "manifest_version": 3,
                        "name": "escaping",
                        "version": "1.0.0",
                        "host_permissions": ["https://*.example.com/*"],
                        "content_scripts": [
                            { "matches": ["https://*.example.com/*"], "js": ["../escape.js"] }
                        ]
                    }"#,
                ),
                ("escape.js", "throw new Error('should not run');"),
            ],
        );
        let mut host = ExtensionHost::new();
        host.load_from_dir(&escaping).unwrap();
        let document = Rc::new(RefCell::new(vhe_html::parse(
            "<html><body><div id=\"app\">before</div></body></html>",
        )));
        assert_eq!(
            host.inject_content_scripts(
                "https://app.example.com/page",
                RunAt::DocumentEnd,
                Rc::clone(&document),
            ),
            0
        );
        std::fs::remove_dir_all(&escaping).ok();
    }
}
