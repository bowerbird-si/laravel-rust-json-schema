use crate::pointer::percent_decode;
use crate::{Draft, JsonPointer, SchemaError, SecurityLimits, UriResolver};
use serde_json::Value;
use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(crate) const PROVIDED: &str = "schema-internal:///provided";

/// Explicit resource retrieval, corresponding to PHP's `UriRetrieverInterface`.
///
/// The implementation controls allowed schemes, hosts, file paths, and payload sizes.
pub trait SchemaRetriever: Send + Sync {
    /// Retrieves a document by its absolute URI without a fragment, like PHP's `retrieve`.
    fn retrieve(&self, uri: &str) -> Result<Value, SchemaError>;
}

impl<F> SchemaRetriever for F
where
    F: Fn(&str) -> Result<Value, SchemaError> + Send + Sync,
{
    fn retrieve(&self, uri: &str) -> Result<Value, SchemaError> {
        self(uri)
    }
}

/// Offline schema registry corresponding to PHP's `SchemaStorage`.
///
/// ```
/// # use laravel_rust_json_schema_core::SchemaStorage;
/// # use serde_json::json;
/// let mut storage = SchemaStorage::new();
/// storage.add_schema("https://example.test/number", json!({"type": "number"}))?;
/// assert_eq!(storage.resolve_ref("https://example.test/number")?, json!({"type":"number"}));
/// # Ok::<(), laravel_rust_json_schema_core::SchemaError>(())
/// ```
#[derive(Clone, Default)]
pub struct SchemaStorage {
    resources: Resources,
    registrations: Resources,
    registered_bases: HashSet<String>,
    retrieved: Resources,
    retrieved_nodes: usize,
    retrieved_bytes: usize,
    embedded: HashMap<String, Node>,
    retriever: Option<Arc<dyn SchemaRetriever>>,
    pub(crate) limits: SecurityLimits,
}

#[derive(Clone)]
pub(crate) struct Node {
    document: Arc<Document>,
    pointer: String,
}

struct Document {
    value: Value,
    sites: HashMap<String, Site>,
    strict_error: Option<String>,
}

struct Site {
    base: Arc<str>,
    dialect: Option<Draft>,
    strict_error: Option<Arc<str>>,
}

impl Node {
    pub(crate) fn local_scope<'a>(&self, local: &'a Resources) -> Option<&'a Resources> {
        local
            .get(PROVIDED)
            .filter(|root| Arc::ptr_eq(&self.document, &root.document))
            .map(|_| local)
    }

    pub(crate) fn value(&self) -> &Value {
        // Nodes are only constructed from paths that exist in their document.
        self.document.value.pointer(&self.pointer).unwrap_or(&Value::Null)
    }

    pub(crate) fn child(&self, path: &[&str]) -> Self {
        let mut pointer = self.pointer.clone();
        append_path(&mut pointer, path);
        Self {
            document: Arc::clone(&self.document),
            pointer,
        }
    }

    pub(crate) fn identity(&self) -> (*const (), &str) {
        (Arc::as_ptr(&self.document).cast(), &self.pointer)
    }

    pub(crate) fn document_ptr(&self) -> *const () {
        Arc::as_ptr(&self.document).cast()
    }

    pub(crate) fn is_root(&self) -> bool {
        self.pointer.is_empty()
    }

    pub(crate) fn root(&self) -> Self {
        Self {
            document: Arc::clone(&self.document),
            pointer: String::new(),
        }
    }

    pub(crate) fn site_strict_error(&self) -> Option<&str> {
        self.site().and_then(|site| site.strict_error.as_deref())
    }

    pub(crate) fn document_strict_error(&self) -> Option<&str> {
        self.document.strict_error.as_deref()
    }

    fn site(&self) -> Option<&Site> {
        let mut pointer = self.pointer.as_str();
        loop {
            if let Some(site) = self.document.sites.get(pointer) {
                return Some(site);
            }
            pointer = pointer.rsplit_once('/')?.0;
        }
    }

    pub(crate) fn dialect(&self) -> Option<Draft> {
        self.site().and_then(|site| site.dialect)
    }

    pub(crate) fn base(&self) -> &str {
        self.site().map_or(PROVIDED, |site| &site.base)
    }
}

impl SchemaStorage {
    /// Creates PHP-style schema storage with bundled meta-schemas and offline resolution.
    pub fn new() -> Self {
        Self::default()
    }

    /// Installs the explicit counterpart of PHP's `UriRetrieverInterface`.
    #[must_use]
    pub fn with_retriever(mut self, retriever: impl SchemaRetriever + 'static) -> Self {
        self.clear_retrieved();
        self.retriever = Some(Arc::new(retriever));
        self
    }

    /// Sets the limits for indexing and reference resolution.
    #[must_use]
    pub fn with_limits(mut self, limits: SecurityLimits) -> Self {
        if self.limits != limits {
            self.clear_retrieved();
            self.limits = limits;
        }
        self
    }

    fn clear_retrieved(&mut self) {
        self.retrieved.clear();
        self.retrieved_nodes = 0;
        self.retrieved_bytes = 0;
    }

    /// Registers a schema or replaces a resource, like PHP's `addSchema`.
    pub fn add_schema(&mut self, id: &str, schema: impl Borrow<Value>) -> Result<(), SchemaError> {
        let schema = schema.borrow();
        self.limits.check_schema(schema)?;
        let (root, aliases) = index(id, schema.clone(), None, None, self.limits)?;
        if let Some(old) = self.registrations.insert(strip_empty_fragment(id).into(), root) {
            self.resources
                .retain(|_, node| !Arc::ptr_eq(&node.document, &old.document));
        }
        self.resources.extend(aliases);
        self.registered_bases = self
            .registrations
            .keys()
            .chain(self.resources.keys())
            .map(|uri| resource_base(uri).to_owned())
            .collect();
        // Registration can change how cached documents' references resolve.
        self.clear_retrieved();
        Ok(())
    }

    /// Retrieves a registered, embedded, or explicitly retrievable schema, like PHP's `getSchema`.
    pub fn get_schema(&mut self, id: &str) -> Result<Value, SchemaError> {
        Ok(self.lookup(id, None)?.value().clone())
    }

    /// Follows a reference and its leading reference chain, like PHP's `resolveRef`.
    pub fn resolve_ref(&mut self, ref_uri: &str) -> Result<Value, SchemaError> {
        let local = HashMap::new();
        let node = self.lookup(ref_uri, None)?;
        self.follow(node, &local, 1)
    }

    /// Resolves a supplied schema's leading references, like PHP's `resolveRefSchema`.
    pub fn resolve_ref_schema(&mut self, schema: &Value) -> Result<Value, SchemaError> {
        self.limits.check_schema(schema)?;
        let (node, local) = index(PROVIDED, schema.clone(), None, None, self.limits)?;
        self.follow(node, &local, 0)
    }

    fn follow(&mut self, mut node: Node, local: &Resources, mut hops: usize) -> Result<Value, SchemaError> {
        let mut seen = HashSet::new();
        let mut held = Vec::new();
        loop {
            if hops > self.limits.max_ref_hops {
                return Err(SchemaError::LimitExceeded("max_ref_hops"));
            }
            let Some(reference) = node.value().get("$ref").and_then(Value::as_str) else {
                return Ok(node.value().clone());
            };
            let (document, path) = node.identity();
            if !seen.insert((document, path.to_owned())) {
                return Err(SchemaError::CyclicReference(reference.into()));
            }
            let uri = UriResolver::resolve(reference, node.base())?;
            let next = self.lookup(&uri, node.local_scope(local))?;
            held.push(node);
            node = next;
            hops += 1;
        }
    }

    pub(crate) fn lookup_registered(&mut self, uri: &str) -> Result<Node, SchemaError> {
        let base = resource_base(uri);
        if !self.registered_bases.contains(base) {
            return Err(SchemaError::ResourceNotFound(uri.into()));
        }
        self.lookup(uri, None)
    }

    pub(crate) fn lookup(&mut self, uri: &str, local: Option<&Resources>) -> Result<Node, SchemaError> {
        let key = strip_empty_fragment(uri);
        let (base, fragment) = uri.split_once('#').unwrap_or((uri, ""));
        if let Some(draft) = Draft::from_uri(base) {
            if !self.embedded.contains_key(base) {
                let (root, aliases) = embedded(draft)?;
                self.embedded.extend(aliases);
                self.embedded.insert(base.into(), root);
            }
        } else if self.find(key, local).is_none() && self.find(base, local).is_none() {
            if self.registered_bases.contains(base) {
                return Err(SchemaError::ResourceNotFound(uri.into()));
            }
            if let Some(retriever) = self.retriever.as_ref() {
                let schema = retriever.retrieve(base)?;
                let nodes = self.limits.check_schema(&schema)?;
                let remaining_nodes = self.limits.max_schema_nodes.saturating_sub(self.retrieved_nodes);
                if nodes > remaining_nodes {
                    return Err(SchemaError::LimitExceeded("max_cached_schema_nodes"));
                }
                let mut bytes = self.limits.index_budget().saturating_sub(self.retrieved_bytes);
                visit_tree(&schema, 0, self.limits.max_depth, &mut |value| {
                    debit(&mut bytes, value_bytes(value), "max_cached_schema_bytes")
                })?;
                let (_, aliases, index_bytes) = index_document(base, schema, None, None, self.limits)?;
                debit(&mut bytes, index_bytes, "max_cached_schema_bytes")?;
                self.retrieved
                    .extend(aliases.into_iter().filter(|(id, _)| resource_base(id) == base));
                self.retrieved_nodes += nodes;
                self.retrieved_bytes = self.limits.index_budget() - bytes;
            } else {
                let parts = UriResolver::parse(base)?;
                return if parts.scheme.is_some() && parts.scheme.as_deref() != Some("schema-internal") {
                    Err(SchemaError::RemoteRetrievalDisabled(base.into()))
                } else {
                    Err(SchemaError::ResourceNotFound(base.into()))
                };
            }
        }
        if let Some(node) = self.find(key, local) {
            return Ok(node.clone());
        }
        let node = self
            .find(base, local)
            .ok_or_else(|| SchemaError::ResourceNotFound(base.into()))?;
        if fragment.is_empty() {
            return Ok(node.clone());
        }
        if let Some(fragment) = percent_decode(fragment).filter(|fragment| !fragment.starts_with('/'))
            && let Some(anchor) = self.find(&format!("{base}#{fragment}"), local)
        {
            return Ok(anchor.clone());
        }
        let pointer = JsonPointer::parse(uri)?;
        let relative = pointer
            .property_paths()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let target = node.child(&relative);
        if target.document.value.pointer(&target.pointer).is_none() {
            return Err(SchemaError::UnresolvablePointer(uri.into()));
        }
        Ok(target)
    }

    fn find<'a>(&'a self, uri: &str, local: Option<&'a Resources>) -> Option<&'a Node> {
        let base = resource_base(uri);
        if Draft::from_uri(base).is_some() {
            return self.embedded.get(uri);
        }
        if self.registered_bases.contains(base) {
            return self.registrations.get(uri).or_else(|| self.resources.get(uri));
        }
        local
            .and_then(|scope| scope.get(uri))
            .or_else(|| self.retrieved.get(uri))
    }
}

pub(crate) type Resources = HashMap<String, Node>;

pub(crate) fn index(
    id: &str,
    value: Value,
    dialect: Option<Draft>,
    compat: Option<bool>,
    limits: SecurityLimits,
) -> Result<(Node, Resources), SchemaError> {
    index_document(id, value, dialect, compat, limits).map(|(root, aliases, _)| (root, aliases))
}

fn index_document(
    id: &str,
    value: Value,
    dialect: Option<Draft>,
    compat: Option<bool>,
    limits: SecurityLimits,
) -> Result<(Node, Resources, usize), SchemaError> {
    UriResolver::parse(id)?;
    if !value.is_object() && !value.is_boolean() {
        return Err(SchemaError::InvalidSchema("expected an object or boolean".into()));
    }
    let base = Arc::<str>::from(strip_empty_fragment(id));
    let mut aliases = HashMap::new();
    let mut sites = HashMap::new();
    let mut scanner = Scanner {
        aliases: &mut aliases,
        sites: &mut sites,
        compat,
        remaining: limits.index_budget(),
        document_strict_error: None,
    };
    scanner.visit(&value, "", &base, dialect, None)?;
    scanner.charge(base.len())?;
    let used = limits.index_budget() - scanner.remaining;
    let strict_error = scanner.document_strict_error;
    aliases.insert(base.to_string(), String::new());
    let document = Arc::new(Document {
        value,
        sites,
        strict_error,
    });
    let resources = aliases
        .into_iter()
        .map(|(uri, pointer)| {
            (
                uri,
                Node {
                    document: Arc::clone(&document),
                    pointer,
                },
            )
        })
        .collect();
    Ok((
        Node {
            document,
            pointer: String::new(),
        },
        resources,
        used,
    ))
}

struct Scanner<'a> {
    aliases: &'a mut HashMap<String, String>,
    sites: &'a mut HashMap<String, Site>,
    compat: Option<bool>,
    remaining: usize,
    document_strict_error: Option<String>,
}

impl Scanner<'_> {
    fn charge(&mut self, bytes: usize) -> Result<(), SchemaError> {
        debit(&mut self.remaining, bytes, "max_schema_index_bytes")
    }

    fn alias(&mut self, uri: String, path: &str) -> Result<(), SchemaError> {
        if !self.aliases.contains_key(&uri) {
            self.charge(uri.len().saturating_add(path.len()))?;
            self.aliases.insert(uri, path.into());
        }
        Ok(())
    }

    fn visit(
        &mut self,
        value: &Value,
        path: &str,
        inherited: &Arc<str>,
        dialect: Option<Draft>,
        inherited_strict_error: Option<&Arc<str>>,
    ) -> Result<(), SchemaError> {
        if !value.is_object() && !value.is_boolean() {
            return Ok(());
        }
        let (dialect, site_strict_error) = if self.compat == Some(false) {
            (Some(strict_dialect(value, dialect.unwrap_or_default())?), None)
        } else {
            let mut site_error = inherited_strict_error.cloned();
            let resolved = match value.get("$schema") {
                Some(raw) => match raw.as_str().and_then(Draft::from_uri) {
                    Some(draft) => {
                        site_error = None;
                        Some(draft)
                    }
                    None => {
                        let msg: Arc<str> = Arc::from("unsupported or invalid $schema dialect");
                        if self.document_strict_error.is_none() {
                            self.document_strict_error = Some(msg.to_string());
                        }
                        site_error = Some(msg);
                        dialect
                    }
                },
                None => dialect,
            };
            if self.document_strict_error.is_none()
                && let Err(SchemaError::InvalidSchema(msg)) =
                    strict_dialect(value, resolved.unwrap_or_default())
            {
                self.document_strict_error = Some(msg);
            }
            (resolved, site_error)
        };
        let id = match (self.compat, dialect) {
            (Some(true) | None, _) => value.get("$id").or_else(|| value.get("id")),
            (_, Some(Draft::Draft3 | Draft::Draft4)) => value.get("id"),
            _ => value.get("$id"),
        }
        .and_then(Value::as_str);
        let modern = dialect == Some(Draft::Draft2019_09);
        let base = if let Some(id) = id.filter(|_| modern || path.is_empty() || value.get("$ref").is_none()) {
            if id.len() > self.remaining {
                return Err(SchemaError::LimitExceeded("max_schema_index_bytes"));
            }
            let uri = UriResolver::resolve(id, inherited)?;
            let (base, fragment) = uri.split_once('#').unwrap_or((&uri, ""));
            if !id.starts_with('#') {
                self.alias(base.into(), path)?;
            }
            if !fragment.is_empty() {
                let name = percent_decode(fragment).unwrap_or_else(|| fragment.into());
                self.alias(format!("{base}#{name}"), path)?;
            }
            if base == inherited.as_ref() {
                Arc::clone(inherited)
            } else {
                Arc::from(base)
            }
        } else {
            Arc::clone(inherited)
        };
        if (modern || self.compat != Some(false))
            && let Some(anchor) = value.get("$anchor").and_then(Value::as_str)
        {
            if anchor.len() > self.remaining {
                return Err(SchemaError::LimitExceeded("max_schema_index_bytes"));
            }
            self.alias(format!("{base}#{anchor}"), path)?;
        }
        self.charge(path.len().saturating_add(if Arc::ptr_eq(inherited, &base) {
            0
        } else {
            base.len()
        }))?;
        self.sites.insert(
            path.into(),
            Site {
                base: Arc::clone(&base),
                dialect,
                strict_error: site_strict_error.clone(),
            },
        );
        let Some(object) = value.as_object() else {
            return Ok(());
        };
        let strict_ref = site_strict_error.as_ref();
        for (key, child) in object {
            match key.as_str() {
                "properties" | "patternProperties" | "definitions" | "$defs" | "dependencies"
                | "dependentSchemas" => {
                    if let Some(entries) = child.as_object() {
                        for (name, schema) in entries {
                            self.child(schema, path, &[key, name], &base, dialect, strict_ref)?;
                        }
                    }
                }
                "items" | "extends" | "type" | "disallow" | "allOf" | "anyOf" | "oneOf" => {
                    if let Some(list) = child.as_array() {
                        for (index, schema) in list.iter().enumerate() {
                            self.child(
                                schema,
                                path,
                                &[key, &index.to_string()],
                                &base,
                                dialect,
                                strict_ref,
                            )?;
                        }
                    } else {
                        self.child(child, path, &[key], &base, dialect, strict_ref)?;
                    }
                }
                "additionalProperties"
                | "additionalItems"
                | "contains"
                | "propertyNames"
                | "not"
                | "if"
                | "then"
                | "else"
                | "unevaluatedItems"
                | "unevaluatedProperties"
                | "contentSchema" => {
                    self.child(child, path, &[key], &base, dialect, strict_ref)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn child(
        &mut self,
        value: &Value,
        path: &str,
        suffix: &[&str],
        base: &Arc<str>,
        dialect: Option<Draft>,
        inherited_strict_error: Option<&Arc<str>>,
    ) -> Result<(), SchemaError> {
        if !value.is_object() && !value.is_boolean() {
            return Ok(());
        }
        let bytes = suffix.iter().fold(path.len(), |len, segment| {
            len.saturating_add(segment.len()).saturating_add(1)
        });
        if bytes > self.remaining {
            return Err(SchemaError::LimitExceeded("max_schema_index_bytes"));
        }
        let mut pointer = path.to_owned();
        append_path(&mut pointer, suffix);
        self.visit(value, &pointer, base, dialect, inherited_strict_error)
    }
}

fn append_path(path: &mut String, suffix: &[&str]) {
    for segment in suffix {
        path.push('/');
        path.push_str(&JsonPointer::encode(segment));
    }
}

fn strip_empty_fragment(uri: &str) -> &str {
    uri.strip_suffix('#').unwrap_or(uri)
}

fn resource_base(uri: &str) -> &str {
    uri.split_once('#').map_or(uri, |(base, _)| base)
}

pub(crate) fn strict_dialect(schema: &Value, fallback: Draft) -> Result<Draft, SchemaError> {
    let draft = match schema.get("$schema") {
        Some(value) => value
            .as_str()
            .and_then(Draft::from_uri)
            .ok_or_else(|| SchemaError::InvalidSchema("unsupported or invalid $schema dialect".into()))?,
        None => fallback,
    };
    if draft == Draft::Draft2019_09 {
        for keyword in ["$recursiveRef", "$recursiveAnchor", "$vocabulary"] {
            if let Some(value) = schema.get(keyword)
                && (keyword != "$vocabulary"
                    || !value.is_object()
                    || value.as_object().is_some_and(|vocabs| {
                        vocabs.values().any(|required| *required != Value::Bool(false))
                    }))
            {
                return Err(SchemaError::InvalidSchema(format!(
                    "unsupported Draft 2019-09 keyword {keyword}"
                )));
            }
        }
    }
    Ok(draft)
}

pub(crate) fn embedded(draft: Draft) -> Result<(Node, Resources), SchemaError> {
    let source = match draft {
        Draft::Draft3 => include_str!("../schemas/json-schema-draft-03.json"),
        Draft::Draft4 => include_str!("../schemas/json-schema-draft-04.json"),
        Draft::Draft6 => include_str!("../schemas/json-schema-draft-06.json"),
        Draft::Draft7 => include_str!("../schemas/json-schema-draft-07.json"),
        Draft::Draft2019_09 => include_str!("../schemas/json-schema-draft-2019-09.json"),
    };
    let mut schema: Value =
        serde_json::from_str(source).map_err(|error| SchemaError::InvalidSchema(error.to_string()))?;
    if matches!(draft, Draft::Draft3 | Draft::Draft4) {
        for name in ["id", "$ref"] {
            if let Some(format) = schema.pointer_mut(&format!("/properties/{name}/format")) {
                *format = Value::String("uri-reference".into());
            }
        }
    }
    index(
        draft.without_fragment(),
        schema,
        Some(draft),
        Some(false),
        SecurityLimits::default(),
    )
}

pub(crate) fn debit(remaining: &mut usize, amount: usize, limit: &'static str) -> Result<(), SchemaError> {
    *remaining = remaining
        .checked_sub(amount)
        .ok_or(SchemaError::LimitExceeded(limit))?;
    Ok(())
}

pub(crate) fn value_bytes(value: &Value) -> usize {
    match value {
        Value::String(text) => text.len(),
        Value::Number(number) => number.as_str().len(),
        Value::Object(object) => object
            .keys()
            .fold(0usize, |size, key| size.saturating_add(key.len())),
        Value::Null | Value::Bool(_) | Value::Array(_) => 0,
    }
}

impl SecurityLimits {
    fn index_budget(self) -> usize {
        self.max_schema_nodes.saturating_mul(128)
    }

    pub(crate) fn check_schema(self, schema: &Value) -> Result<usize, SchemaError> {
        let mut remaining = self.max_schema_nodes;
        visit_tree(schema, 0, self.max_depth, &mut |value| {
            debit(&mut remaining, 1, "max_schema_nodes")?;
            check_numeric(value)
        })?;
        Ok(self.max_schema_nodes - remaining)
    }

    pub(crate) fn check_instance(self, instance: &Value) -> Result<(), SchemaError> {
        visit_tree(instance, 0, self.max_depth, &mut check_numeric)
    }

    pub(crate) fn check_copy(
        self,
        value: &Value,
        depth: usize,
        steps: &mut usize,
        bytes: &mut usize,
    ) -> Result<(), SchemaError> {
        visit_tree(value, depth, self.max_depth, &mut |value| {
            debit(steps, 1, "max_evaluation_steps")?;
            debit(bytes, value_bytes(value), "max_copied_bytes")
        })
    }
}

fn check_numeric(value: &Value) -> Result<(), SchemaError> {
    if let Some(number) = value.as_number() {
        crate::scalar::check_number(number.as_str())?;
    }
    Ok(())
}

pub(crate) fn visit_tree(
    value: &Value,
    depth: usize,
    max: usize,
    visit: &mut impl FnMut(&Value) -> Result<(), SchemaError>,
) -> Result<(), SchemaError> {
    if depth > max {
        return Err(SchemaError::LimitExceeded("max_depth"));
    }
    visit(value)?;
    if let Some(entries) = value.as_object() {
        for child in entries.values() {
            visit_tree(child, depth + 1, max, visit)?;
        }
    } else if let Some(items) = value.as_array() {
        for item in items {
            visit_tree(item, depth + 1, max, visit)?;
        }
    }
    Ok(())
}
