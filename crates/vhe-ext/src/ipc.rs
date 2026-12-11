//! JSON messages exchanged between the browser and the extension host.
//!
//! The transport is deliberately simple: a request names the target extension
//! and the `chrome.*` method; the response carries either a result or an error
//! string. A real OS-level IPC transport is a later phase; this is the message
//! schema that transport will carry.

use crate::json::{Value, parse};

#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionRequest {
    pub extension_id: String,
    pub method: String,
    pub params: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionResponse {
    pub ok: bool,
    pub result: Option<Value>,
    pub error: Option<String>,
}

impl ExtensionRequest {
    pub fn new(extension_id: impl Into<String>, method: impl Into<String>, params: Value) -> Self {
        Self {
            extension_id: extension_id.into(),
            method: method.into(),
            params,
        }
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let value = parse(text).map_err(|error| error.to_string())?;
        let extension_id = value
            .get("extension_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "request is missing extension_id".to_owned())?
            .to_owned();
        let method = value
            .get("method")
            .and_then(Value::as_str)
            .ok_or_else(|| "request is missing method".to_owned())?
            .to_owned();
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        Ok(Self {
            extension_id,
            method,
            params,
        })
    }

    pub fn to_json(&self) -> String {
        Value::Object(vec![
            (
                "extension_id".to_owned(),
                Value::String(self.extension_id.clone()),
            ),
            ("method".to_owned(), Value::String(self.method.clone())),
            ("params".to_owned(), self.params.clone()),
        ])
        .to_json()
    }
}

impl ExtensionResponse {
    pub fn ok(result: Value) -> Self {
        Self {
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            result: None,
            error: Some(message.into()),
        }
    }

    pub fn to_json(&self) -> String {
        let mut entries = vec![("ok".to_owned(), Value::Bool(self.ok))];
        if let Some(result) = &self.result {
            entries.push(("result".to_owned(), result.clone()));
        }
        if let Some(error) = &self.error {
            entries.push(("error".to_owned(), Value::String(error.clone())));
        }
        Value::Object(entries).to_json()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trips() {
        let request = ExtensionRequest::new(
            "abcdefghijklmnopabcdefghijklmnop",
            "storage.local.get",
            Value::Object(vec![("keys".to_owned(), Value::Null)]),
        );
        let decoded = ExtensionRequest::from_json(&request.to_json()).unwrap();
        assert_eq!(decoded, request);
    }

    #[test]
    fn malformed_request_is_rejected() {
        assert!(ExtensionRequest::from_json("{}").is_err());
        assert!(ExtensionRequest::from_json("not json").is_err());
    }

    #[test]
    fn responses_encode_ok_and_error() {
        let ok = ExtensionResponse::ok(Value::Bool(true));
        assert!(ok.to_json().contains("\"ok\":true"));
        let error = ExtensionResponse::error("denied");
        assert!(error.to_json().contains("\"ok\":false"));
    }
}
