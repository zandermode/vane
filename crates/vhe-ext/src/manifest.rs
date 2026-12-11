//! Manifest V3 data model and validation.

use crate::json::Value;
use crate::permissions::PermissionSet;

/// When a content script runs relative to page parsing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunAt {
    DocumentStart,
    #[default]
    DocumentEnd,
    DocumentIdle,
}

impl RunAt {
    /// Parses the manifest spelling (`document_start` and friends).
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "document_start" => Some(RunAt::DocumentStart),
            "document_end" => Some(RunAt::DocumentEnd),
            "document_idle" => Some(RunAt::DocumentIdle),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            RunAt::DocumentStart => "document_start",
            RunAt::DocumentEnd => "document_end",
            RunAt::DocumentIdle => "document_idle",
        }
    }
}

/// How the background service worker source is loaded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackgroundType {
    /// A classic script: evaluated as one unit.
    #[default]
    Classic,
    /// An ES module: relative imports are bundled before evaluation.
    Module,
}

impl BackgroundType {
    /// Parses the manifest spelling (`classic` is the default when absent).
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "classic" => Some(BackgroundType::Classic),
            "module" => Some(BackgroundType::Module),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            BackgroundType::Classic => "classic",
            BackgroundType::Module => "module",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentScript {
    pub matches: Vec<String>,
    pub js: Vec<String>,
    pub css: Vec<String>,
    pub run_at: RunAt,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub manifest_version: u32,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub permissions: Vec<String>,
    pub host_permissions: Vec<String>,
    pub background_service_worker: Option<String>,
    /// Whether the background worker is a classic script or a module.
    pub background_type: BackgroundType,
    pub content_scripts: Vec<ContentScript>,
    pub action_default_title: Option<String>,
    /// Public key material used to derive a stable extension ID.
    pub public_key: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestError {
    pub message: String,
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ManifestError {}

impl ManifestError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl Manifest {
    pub fn from_json(root: &Value) -> Result<Self, ManifestError> {
        let manifest_version = root
            .get("manifest_version")
            .and_then(Value::as_number)
            .ok_or_else(|| ManifestError::new("manifest_version is required"))?
            as u32;
        if manifest_version != 3 {
            return Err(ManifestError::new(format!(
                "unsupported manifest_version {manifest_version}, Vantheor requires 3"
            )));
        }
        let name = require_string(root, "name")?;
        let version = require_string(root, "version")?;
        let description = optional_string(root, "description")?;
        let permissions = string_array(root, "permissions")?;
        let host_permissions = string_array(root, "host_permissions")?;
        let action_default_title = root
            .get("action")
            .and_then(|action| action.get("default_title"))
            .and_then(Value::as_str)
            .map(str::to_owned);

        let background_service_worker = root
            .get("background")
            .and_then(|background| background.get("service_worker"))
            .and_then(Value::as_str)
            .map(str::to_owned);

        let background_type = match root.get("background") {
            None | Some(Value::Null) => BackgroundType::Classic,
            Some(background) => match background.get("type") {
                None | Some(Value::Null) => BackgroundType::Classic,
                Some(Value::String(value)) => BackgroundType::parse(value).ok_or_else(|| {
                    ManifestError::new(format!(
                        "background.type must be classic or module, got {value}"
                    ))
                })?,
                Some(_) => return Err(ManifestError::new("background.type must be a string")),
            },
        };

        let mut content_scripts = Vec::new();
        if let Some(scripts) = root.get("content_scripts") {
            let scripts = scripts
                .as_array()
                .ok_or_else(|| ManifestError::new("content_scripts must be an array"))?;
            for script in scripts {
                content_scripts.push(ContentScript {
                    matches: string_array(script, "matches")?,
                    js: string_array(script, "js")?,
                    css: string_array(script, "css")?,
                    run_at: parse_run_at(script)?,
                });
            }
        }

        let public_key = optional_string(root, "key")?;

        Ok(Self {
            manifest_version,
            name,
            version,
            description,
            permissions,
            host_permissions,
            background_service_worker,
            background_type,
            content_scripts,
            action_default_title,
            public_key,
        })
    }

    pub fn from_slice(bytes: &[u8]) -> Result<Self, ManifestError> {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| ManifestError::new("manifest.json is not valid UTF-8"))?;
        let value = crate::json::parse(text)
            .map_err(|error| ManifestError::new(format!("invalid manifest JSON: {error}")))?;
        Self::from_json(&value)
    }

    pub fn permission_set(&self) -> Result<PermissionSet, ManifestError> {
        PermissionSet::from_lists(&self.permissions, &self.host_permissions)
            .map_err(ManifestError::new)
    }

    /// Derives the extension ID from `key` when present, else from the name.
    pub fn extension_id(&self) -> String {
        let seed = self.public_key.as_deref().unwrap_or(&self.name);
        crate::id::extension_id_from_public_key(seed.as_bytes())
    }

    /// Renders the manifest as compact JSON for `chrome.runtime.getManifest`.
    ///
    /// The source bytes are not retained, so this serialises the validated
    /// model. Fields that are absent in the model are omitted.
    pub fn to_json(&self) -> String {
        let mut entries = vec![
            (
                "manifest_version".to_owned(),
                Value::Number(self.manifest_version as f64),
            ),
            ("name".to_owned(), Value::String(self.name.clone())),
            ("version".to_owned(), Value::String(self.version.clone())),
        ];
        if let Some(description) = &self.description {
            entries.push(("description".to_owned(), Value::String(description.clone())));
        }
        if !self.permissions.is_empty() {
            entries.push((
                "permissions".to_owned(),
                Value::Array(
                    self.permissions
                        .iter()
                        .map(|permission| Value::String(permission.clone()))
                        .collect(),
                ),
            ));
        }
        if !self.host_permissions.is_empty() {
            entries.push((
                "host_permissions".to_owned(),
                Value::Array(
                    self.host_permissions
                        .iter()
                        .map(|permission| Value::String(permission.clone()))
                        .collect(),
                ),
            ));
        }
        if let Some(worker) = &self.background_service_worker {
            let mut background = vec![("service_worker".to_owned(), Value::String(worker.clone()))];
            if self.background_type == BackgroundType::Module {
                background.push(("type".to_owned(), Value::String("module".to_owned())));
            }
            entries.push(("background".to_owned(), Value::Object(background)));
        }
        if !self.content_scripts.is_empty() {
            let scripts = self
                .content_scripts
                .iter()
                .map(|script| {
                    Value::Object(vec![
                        ("matches".to_owned(), strings_to_json(&script.matches)),
                        ("js".to_owned(), strings_to_json(&script.js)),
                        ("css".to_owned(), strings_to_json(&script.css)),
                        (
                            "run_at".to_owned(),
                            Value::String(script.run_at.as_str().to_owned()),
                        ),
                    ])
                })
                .collect();
            entries.push(("content_scripts".to_owned(), Value::Array(scripts)));
        }
        if let Some(title) = &self.action_default_title {
            entries.push((
                "action".to_owned(),
                Value::Object(vec![(
                    "default_title".to_owned(),
                    Value::String(title.clone()),
                )]),
            ));
        }
        if let Some(key) = &self.public_key {
            entries.push(("key".to_owned(), Value::String(key.clone())));
        }
        Value::Object(entries).to_json()
    }
}

fn strings_to_json(values: &[String]) -> Value {
    Value::Array(
        values
            .iter()
            .map(|value| Value::String(value.clone()))
            .collect(),
    )
}

fn require_string(root: &Value, key: &str) -> Result<String, ManifestError> {
    root.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| ManifestError::new(format!("{key} is required and must be a string")))
}

fn optional_string(root: &Value, key: &str) -> Result<Option<String>, ManifestError> {
    match root.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(ManifestError::new(format!("{key} must be a string"))),
    }
}

fn parse_run_at(script: &Value) -> Result<RunAt, ManifestError> {
    match script.get("run_at") {
        None | Some(Value::Null) => Ok(RunAt::DocumentEnd),
        Some(Value::String(value)) => RunAt::parse(value).ok_or_else(|| {
            ManifestError::new(format!(
                "run_at must be document_start, document_end, or document_idle, got {value}"
            ))
        }),
        Some(_) => Err(ManifestError::new("run_at must be a string")),
    }
}

fn string_array(root: &Value, key: &str) -> Result<Vec<String>, ManifestError> {
    match root.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(values)) => {
            let mut output = Vec::with_capacity(values.len());
            for value in values {
                let text = value
                    .as_str()
                    .ok_or_else(|| ManifestError::new(format!("{key} entries must be strings")))?;
                output.push(text.to_owned());
            }
            Ok(output)
        }
        Some(_) => Err(ManifestError::new(format!("{key} must be an array"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "manifest_version": 3,
        "name": "hello-vantheor",
        "version": "1.0.0",
        "description": "minimal test extension",
        "permissions": ["storage"],
        "host_permissions": ["https://*.example.com/*"],
        "background": { "service_worker": "background.js" },
        "content_scripts": [
            { "matches": ["https://*.example.com/*"], "js": ["content.js"], "css": ["content.css"] }
        ],
        "action": { "default_title": "Hello" }
    }"#;

    #[test]
    fn loads_a_valid_manifest_v3() {
        let manifest = Manifest::from_slice(SAMPLE.as_bytes()).unwrap();
        assert_eq!(manifest.manifest_version, 3);
        assert_eq!(manifest.name, "hello-vantheor");
        assert_eq!(manifest.permissions, vec!["storage".to_owned()]);
        assert_eq!(
            manifest.background_service_worker.as_deref(),
            Some("background.js")
        );
        assert_eq!(manifest.content_scripts.len(), 1);
        assert_eq!(
            manifest.content_scripts[0].js,
            vec!["content.js".to_owned()]
        );
        assert_eq!(manifest.action_default_title.as_deref(), Some("Hello"));
        assert_eq!(manifest.extension_id().len(), 32);
        assert_eq!(manifest.background_type, BackgroundType::Classic);
    }

    #[test]
    fn parses_module_background_type() {
        let manifest = Manifest::from_slice(
            br#"{"manifest_version":3,"name":"m","version":"1",
                 "background":{"service_worker":"sw.js","type":"module"}}"#,
        )
        .unwrap();
        assert_eq!(manifest.background_type, BackgroundType::Module);
        assert!(manifest.to_json().contains("\"type\":\"module\""));

        let classic = Manifest::from_slice(
            br#"{"manifest_version":3,"name":"m","version":"1",
                 "background":{"service_worker":"sw.js"}}"#,
        )
        .unwrap();
        assert_eq!(classic.background_type, BackgroundType::Classic);
        assert!(!classic.to_json().contains("\"type\""));

        let error = Manifest::from_slice(
            br#"{"manifest_version":3,"name":"m","version":"1",
                 "background":{"service_worker":"sw.js","type":"worker"}}"#,
        )
        .unwrap_err();
        assert!(error.message.contains("background.type"));
    }

    #[test]
    fn rejects_manifest_v2() {
        let error = Manifest::from_slice(br#"{"manifest_version":2,"name":"x","version":"1"}"#)
            .unwrap_err();
        assert!(error.message.contains("manifest_version"));
    }

    #[test]
    fn requires_name_and_version() {
        assert!(Manifest::from_slice(br#"{"manifest_version":3,"version":"1"}"#).is_err());
        assert!(Manifest::from_slice(br#"{"manifest_version":3,"name":"x"}"#).is_err());
    }

    #[test]
    fn parses_and_validates_run_at() {
        const RUN_AT: &str = r#"{
            "manifest_version": 3,
            "name": "run-at",
            "version": "1.0.0",
            "content_scripts": [
                { "matches": ["https://*.example.com/*"], "js": ["start.js"], "run_at": "document_start" },
                { "matches": ["https://*.example.com/*"], "js": ["idle.js"], "run_at": "document_idle" },
                { "matches": ["https://*.example.com/*"], "js": ["default.js"] }
            ]
        }"#;
        let manifest = Manifest::from_slice(RUN_AT.as_bytes()).unwrap();
        assert_eq!(manifest.content_scripts[0].run_at, RunAt::DocumentStart);
        assert_eq!(manifest.content_scripts[1].run_at, RunAt::DocumentIdle);
        assert_eq!(manifest.content_scripts[2].run_at, RunAt::DocumentEnd);
        assert!(manifest.to_json().contains("\"run_at\":\"document_start\""));

        let invalid = br#"{
            "manifest_version": 3,
            "name": "bad-run-at",
            "version": "1.0.0",
            "content_scripts": [
                { "matches": ["https://*.example.com/*"], "js": ["x.js"], "run_at": "document_never" }
            ]
        }"#;
        let error = Manifest::from_slice(invalid).unwrap_err();
        assert!(error.message.contains("run_at"));
    }
}
