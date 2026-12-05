//! Reading an ai-detection-spec catalog document (SPEC.md 4) into the catalog and route
//! registry the matcher works in.
//!
//! Port of `from_document` in the vendored `classify.py`, and of `Matcher.from_source` in
//! the engine's `discovery/catalog.py` around it. The messages are the engine's, since a
//! refused catalog's message is what a scan outcome carries.
//!
//! NOT PORTED: validation against `catalog.schema.json` (the engine runs jsonschema first),
//! and the refusal of a duplicate JSON key. The vendored catalog passes both; a catalog
//! supplied in a source config that fails either is refused by the engine and may be read
//! here, or refused with a different message.

use std::collections::HashSet;

use deckard_core::py;
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::Value;

/// `FORMATS`: the catalog document versions this matcher reads.
pub const FORMATS: &[&str] = &["ai-detection-spec/0.2"];

/// The match modes the spec declares (`MATCH_MODES`).
pub const MATCH_MODES: &[&str] = &["exact", "prefix", "exact-normalised", "home-dir", "home-prefix", "tool-dir"];

/// A catalog the engine refuses, and how: `configuration` is a
/// `DiscoveryConfigurationError` (the source's to fix), otherwise a plain `ValueError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogError {
    pub configuration: bool,
    pub message: String,
}

impl CatalogError {
    fn config(message: impl Into<String>) -> Self {
        Self { configuration: true, message: message.into() }
    }
}

impl std::fmt::Display for CatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CatalogError {}

/// One catalog agent, as `from_document` builds its entry: identity, and each route's
/// values in identifier order.
#[derive(Debug, Clone)]
pub struct Agent {
    pub id: String,
    pub name: Value,
    pub classification: Value,
    /// Route name to the values the agent's identifiers put on it, in document order.
    pub values: IndexMap<String, Vec<String>>,
    /// (route, value) pairs whose identifier is `superseded`.
    pub superseded: HashSet<(String, String)>,
}

/// One route of the registry, `bindings` dropped.
#[derive(Debug, Clone)]
pub struct Route {
    pub fields: IndexMap<String, Value>,
}

impl Route {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.fields.get(key)
    }

    /// A member read as Python reads `r.get(key)` in a condition.
    pub fn truthy(&self, key: &str) -> bool {
        self.get(key).is_some_and(truthy)
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Value::as_str)
    }
}

/// The route registry, in declaration order: order decides ties.
#[derive(Debug, Clone)]
pub struct Routes {
    pub routes: IndexMap<String, Route>,
}

#[derive(Debug, Clone)]
pub struct Document {
    pub agents: Vec<Agent>,
    pub routes: Routes,
}

/// Python truthiness of a JSON value.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python's `str()` of a JSON value, as far as a catalog's strings and numbers need.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => py_repr(other),
    }
}

/// Python's `repr()` of a JSON value.
pub fn py_repr(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => py::repr(s),
        Value::Array(a) => format!("[{}]", a.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter().map(|(k, v)| format!("{}: {}", py::repr(k), py_repr(v))).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// The parts of a document whose key order matters, read straight from its text: a
/// parsed `Value` keeps no order.
#[derive(Deserialize)]
struct Ordered {
    #[serde(default)]
    routes: IndexMap<String, IndexMap<String, Value>>,
}

const WHERE: &str = "the catalog document";

/// `Matcher.from_source`'s reading of a catalog document's text.
pub fn read(text: &str) -> Result<Document, CatalogError> {
    let doc: Value = serde_json::from_str(text).map_err(|e| {
        // Python's message, which is what the engine quotes; serde's if Python would
        // have read what serde refused (NaN, a lone surrogate).
        let message = deckard_core::pyjson::loads(text.as_bytes()).err().unwrap_or_else(|| e.to_string());
        CatalogError::config(format!("catalog is not JSON: {message}"))
    })?;
    if !doc.as_object().is_some_and(|o| o.contains_key("format")) {
        return Err(CatalogError::config(
            "catalog is not a catalog document: it names no `format`. This engine reads \
             ai-detection-spec catalog documents, such as the catalog.json a release attaches",
        ));
    }
    let fmt = &doc["format"];
    if !fmt.as_str().is_some_and(|f| FORMATS.contains(&f)) {
        return Err(CatalogError::config(format!(
            "classify: {WHERE} is format {}, and this matcher reads {}. Refusing it rather than \
             matching nothing (SPEC.md 10).",
            py_repr(fmt),
            FORMATS.join(", ")
        )));
    }
    let fmt = fmt.as_str().unwrap_or_default();
    let not_a_document = |what: &str| {
        CatalogError::config(format!("classify: {WHERE} says {} and is not a catalog document: {what}", py::repr(fmt)))
    };
    let key = |v: &Value, k: &str| -> Result<Value, CatalogError> {
        v.get(k).cloned().ok_or_else(|| not_a_document(&format!("KeyError {}", py::repr(k))))
    };

    // The registry, in order.
    let ordered: Ordered = serde_json::from_str(text).map_err(|e| not_a_document(&format!("TypeError {e}")))?;
    key(&doc, "platforms")?;
    key(&doc, "platform_groups")?;
    key(&doc, "routes")?;
    let routes = Routes {
        routes: ordered
            .routes
            .into_iter()
            .map(|(name, fields)| (name, Route { fields: fields.into_iter().filter(|(k, _)| k != "bindings").collect() }))
            .collect(),
    };

    let mut agents = Vec::new();
    let mut stray = std::collections::BTreeSet::new();
    let own: HashSet<&String> = routes
        .routes
        .iter()
        .filter(|(_, r)| !r.truthy("values_from") && !r.truthy("retired"))
        .map(|(n, _)| n)
        .collect();
    let listed = key(&doc, "agents")?;
    let listed = listed.as_array().ok_or_else(|| not_a_document("TypeError agents is not a list"))?;
    for a in listed {
        let id = key(a, "id")?;
        let name = key(a, "name")?;
        let classification = key(a, "classification")?;
        key(a, "platforms")?;
        let mut values: IndexMap<String, Vec<String>> = IndexMap::new();
        let mut superseded = HashSet::new();
        let identifiers = key(a, "identifiers")?;
        let identifiers =
            identifiers.as_array().ok_or_else(|| not_a_document("TypeError identifiers is not a list"))?;
        for ident in identifiers {
            let route = py_str(&key(ident, "route")?);
            let value = py_str(&key(ident, "value")?);
            values.entry(route.clone()).or_default().push(value.clone());
            if key(ident, "status")? == "superseded" {
                key(ident, "superseded")?;
                superseded.insert((route.clone(), value));
            }
            if !own.contains(&route) {
                stray.insert(format!("{} on {}", py_str(&id), py::repr(&route)));
            }
        }
        agents.push(Agent { id: py_str(&id), name, classification, values, superseded });
    }
    if !stray.is_empty() {
        return Err(CatalogError::config(format!(
            "classify: {WHERE} puts identifiers where no route indexes them -- an undeclared, borrowing \
             or retired route (SPEC.md 4.4 rules 1 and 2): {}",
            stray.into_iter().collect::<Vec<_>>().join(", ")
        )));
    }
    Ok(Document { agents, routes })
}
