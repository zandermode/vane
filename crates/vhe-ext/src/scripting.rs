//! Host-side execution for `chrome.scripting.executeScript`.
//!
//! Every injection runs in a fresh isolated engine bound to the target tab's
//! document and shares the owning extension's permissions, storage, tabs and
//! alarms. Globals do not survive between injections because Vantheor does not
//! keep a persistent content-script world per tab yet; each call is a complete
//! script run, exactly like a content script loaded on demand.

use std::cell::RefCell;
use std::rc::Rc;

use vhe_html::Document;

use crate::api::{ScriptInjection, ScriptingExecutor};
use crate::json::Value;
use crate::script::{EngineApi, engine_with_api};

/// Documents currently attached to browser tabs, keyed by tab id.
pub type TabDocuments = Rc<RefCell<Vec<(i64, Rc<RefCell<Document>>)>>>;

/// Executor that runs injections on real tab documents on the `vhe-js` engine.
pub(crate) struct DomScriptingHost {
    api: EngineApi,
    documents: TabDocuments,
}

impl DomScriptingHost {
    pub(crate) fn new(api: EngineApi, documents: TabDocuments) -> Self {
        Self { api, documents }
    }
}

impl ScriptingExecutor for DomScriptingHost {
    fn execute(&mut self, injection: &ScriptInjection) -> Result<Value, String> {
        let document = {
            let documents = self.documents.borrow();
            documents
                .iter()
                .find(|(tab_id, _)| *tab_id == injection.tab_id)
                .map(|(_, document)| Rc::clone(document))
        }
        .ok_or_else(|| format!("no document loaded for tab {}", injection.tab_id))?;
        let mut api = self.api.clone();
        // A nested executeScript would recurse into a second fresh engine; the
        // injected script gets no scripting host so the call fails explicitly.
        api.scripting = None;
        api.package_root = None;
        let mut engine = engine_with_api(api);
        engine.attach_document(document);
        let value = engine
            .eval(&injection.source)
            .map_err(|error| error.to_string())?;
        crate::script::js_to_json(&value)
    }
}
