//! Vantheor Extension Platform.
//!
//! Provides the Manifest V3 data model, extension IDs, host/permission matching,
//! package installation with Ed25519 signature verification, an isolated
//! extension host with a JSON request protocol, and a `chrome.*` surface
//! covering `storage.local`, `runtime`, `tabs`, `alarms` and
//! `scripting.executeScript`. Methods outside that surface return `NotSupported`
//! rather than faking behaviour. Service-worker and content-script sources run
//! on the self-developed `vhe-js` engine, each in its own isolated global
//! environment. Calls accept callbacks or return promises, `runtime.sendMessage`
//! queues onto an explicit message bus drained by
//! [`runtime::ExtensionHost::pump_messages`], and `runtime.connect` ports use
//! the same bus. Background workers have an explicit start/suspend/wake
//! lifecycle, and content scripts are injected per `run_at` stage. Module
//! service workers (`background.type: "module"`) are flattened into classic
//! scripts with relative and `node_modules` imports, namespace bindings,
//! literal dynamic `import()`, re-exports, destructuring exports, multi-line
//! `import`/`export` lists and import cycles. Namespace objects remain snapshots
//! and rewriting stays token based without full lexical scope analysis.

pub mod api;
pub mod id;
pub mod install;
pub mod ipc;
pub mod json;
pub mod manifest;
pub mod messaging;
pub mod module;
pub mod permissions;
pub mod runtime;
pub mod script;
pub mod scripting;

pub use api::{
    Alarm, ApiContext, ApiError, ExtensionStorage, OutgoingMessage, PortAction, ScriptInjection,
    ScriptingExecutor, TabInfo, dispatch, dispatch_scripting_call, dispatch_with_context,
};
pub use id::{extension_id_from_public_key, is_valid_extension_id, sha256};
pub use install::{
    InstallError, InstallOptions, InstalledExtension, Package, SignatureInfo, available_update,
    compare_versions, install, latest_installed, list_installed, read_package, uninstall,
};
pub use ipc::{ExtensionRequest, ExtensionResponse};
pub use manifest::{ContentScript, Manifest, ManifestError, RunAt};
pub use messaging::{MessageBus, PortLink, QueuedMessage, QueuedPortEvent};
pub use permissions::{HostPattern, PermissionSet};
pub use runtime::{ExecutionContext, ExtensionHost, LoadError, LoadedExtension};
pub use script::{ScriptError, ScriptOutcome};
pub use scripting::TabDocuments;
