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
    retrieved: Resources,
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
}

struct Site {
    base: Arc<str>,
    dialect: Option<Draft>,
}

impl Node {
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
        self.retriever = Some(Arc::new(retriever));
        self
    }

    /// Sets the limits for indexing and reference resolution.
    #[must_use]
    pub fn with_limits(mut self, limits: SecurityLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Registers a schema or replaces a resource, like PHP's `addSchema`.
    pub fn add_schema(&mut self, id: &str, schema: impl Borrow<Value>) -> Result<(), SchemaError> {
        let schema = schema.borrow();
        self.limits.check_schema(schema)?;
        let (root, aliases) = index(id, schema.clone(), None, None)?;
        if let Some(old) = self.registrations.insert(strip_empty_fragment(id).into(), root) {
            self.resources
                .retain(|_, node| !Arc::ptr_eq(&node.document, &old.document));
        }
        self.resources.extend(aliases);
        Ok(())
    }

    /// Retrieves a registered, embedded, or explicitly retrievable schema, like PHP's `getSchema`.
    pub fn get_schema(&mut self, id: &str) -> Result<Value, SchemaError> {
        Ok(self.lookup(id, &HashMap::new())?.value().clone())
    }

    /// Follows a reference and its leading reference chain, like PHP's `resolveRef`.
    pub fn resolve_ref(&mut self, ref_uri: &str) -> Result<Value, SchemaError> {
        let local = HashMap::new();
        let node = self.lookup(ref_uri, &local)?;
        self.follow(node, &local, 1)
    }

    /// Resolves a supplied schema's leading references, like PHP's `resolveRefSchema`.
    pub fn resolve_ref_schema(&mut self, schema: &Value) -> Result<Value, SchemaError> {
        self.limits.check_schema(schema)?;
        let (node, local) = index(PROVIDED, schema.clone(), None, None)?;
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
            let next = self.lookup(&uri, local)?;
            held.push(node);
            node = next;
            hops += 1;
        }
    }

    pub(crate) fn lookup_registered(&mut self, uri: &str) -> Result<Node, SchemaError> {
        let registered = |key| self.registrations.contains_key(key) || self.resources.contains_key(key);
        let base = uri.split_once('#').map_or(uri, |(base, _)| base);
        if !registered(strip_empty_fragment(uri)) && !registered(base) {
            return Err(SchemaError::ResourceNotFound(uri.into()));
        }
        self.lookup(uri, &Resources::new())
    }

    pub(crate) fn lookup(&mut self, uri: &str, local: &Resources) -> Result<Node, SchemaError> {
        let key = strip_empty_fragment(uri);
        if let Some(node) = self.find(key, local) {
            return Ok(node.clone());
        }
        let (base, fragment) = uri
            .split_once('#')
            .map_or((uri, ""), |(base, fragment)| (base, fragment));
        if self.find(base, local).is_none() {
            if let Some(draft) = Draft::from_uri(base) {
                let (root, aliases) = embedded(draft)?;
                self.embedded.extend(aliases);
                self.embedded.insert(base.into(), root);
            } else if let Some(retriever) = self.retriever.as_ref() {
                let schema = retriever.retrieve(base)?;
                self.limits.check_schema(&schema)?;
                let (_, aliases) = index(base, schema, None, None)?;
                for (id, node) in aliases {
                    let resource = id.split_once('#').map_or(id.as_str(), |(resource, _)| resource);
                    if Draft::from_uri(resource).is_none() {
                        self.retrieved.entry(id).or_insert(node);
                    }
                }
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

    fn find<'a>(&'a self, uri: &str, local: &'a Resources) -> Option<&'a Node> {
        local
            .get(uri)
            .or_else(|| self.registrations.get(uri))
            .or_else(|| self.resources.get(uri))
            .or_else(|| self.embedded.get(uri))
            .or_else(|| self.retrieved.get(uri))
    }
}

pub(crate) type Resources = HashMap<String, Node>;

pub(crate) fn index(
    id: &str,
    value: Value,
    dialect: Option<Draft>,
    compat: Option<bool>,
) -> Result<(Node, Resources), SchemaError> {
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
    };
    scanner.visit(&value, "", &base, dialect)?;
    aliases.insert(base.to_string(), String::new());
    let document = Arc::new(Document { value, sites });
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
    ))
}

struct Scanner<'a> {
    aliases: &'a mut HashMap<String, String>,
    sites: &'a mut HashMap<String, Site>,
    compat: Option<bool>,
}

impl Scanner<'_> {
    fn visit(
        &mut self,
        value: &Value,
        path: &str,
        inherited: &Arc<str>,
        dialect: Option<Draft>,
    ) -> Result<(), SchemaError> {
        if !value.is_object() && !value.is_boolean() {
            return Ok(());
        }
        let dialect = value
            .get("$schema")
            .and_then(Value::as_str)
            .and_then(Draft::from_uri)
            .or(dialect);
        let id = match (self.compat, dialect) {
            (Some(true) | None, _) => value.get("$id").or_else(|| value.get("id")),
            (_, Some(Draft::Draft3 | Draft::Draft4)) => value.get("id"),
            _ => value.get("$id"),
        }
        .and_then(Value::as_str);
        let modern = dialect == Some(Draft::Draft2019_09);
        let base = if let Some(id) = id.filter(|_| modern || path.is_empty() || value.get("$ref").is_none()) {
            let uri = UriResolver::resolve(id, inherited)?;
            let (base, fragment) = uri.split_once('#').unwrap_or((&uri, ""));
            if !id.starts_with('#') {
                self.aliases.entry(base.into()).or_insert_with(|| path.into());
            }
            if !fragment.is_empty() {
                let name = percent_decode(fragment).unwrap_or_else(|| fragment.into());
                self.aliases
                    .entry(format!("{base}#{name}"))
                    .or_insert_with(|| path.into());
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
            self.aliases
                .entry(format!("{base}#{anchor}"))
                .or_insert_with(|| path.into());
        }
        self.sites.insert(
            path.into(),
            Site {
                base: Arc::clone(&base),
                dialect,
            },
        );
        let Some(object) = value.as_object() else {
            return Ok(());
        };
        for (key, child) in object {
            match key.as_str() {
                "properties" | "patternProperties" | "definitions" | "$defs" | "dependencies"
                | "dependentSchemas" => {
                    if let Some(entries) = child.as_object() {
                        for (name, schema) in entries {
                            self.child(schema, path, &[key, name], &base, dialect)?;
                        }
                    }
                }
                "items" | "extends" | "type" | "disallow" | "allOf" | "anyOf" | "oneOf" => {
                    if let Some(list) = child.as_array() {
                        for (index, schema) in list.iter().enumerate() {
                            self.child(schema, path, &[key, &index.to_string()], &base, dialect)?;
                        }
                    } else {
                        self.child(child, path, &[key], &base, dialect)?;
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
                    self.child(child, path, &[key], &base, dialect)?;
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
    ) -> Result<(), SchemaError> {
        let mut pointer = path.to_owned();
        append_path(&mut pointer, suffix);
        self.visit(value, &pointer, base, dialect)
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

fn embedded(draft: Draft) -> Result<(Node, Resources), SchemaError> {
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
    index(draft.without_fragment(), schema, Some(draft), Some(false))
}

impl SecurityLimits {
    pub(crate) fn check_schema(self, schema: &Value) -> Result<(), SchemaError> {
        self.check_tree(schema, Some(self.max_schema_nodes))
    }

    pub(crate) fn check_instance(self, instance: &Value) -> Result<(), SchemaError> {
        self.check_tree(instance, None)
    }

    pub(crate) fn check_copy(
        self,
        value: &Value,
        depth: usize,
        budget: &mut usize,
    ) -> Result<(), SchemaError> {
        let max_depth = self
            .max_depth
            .checked_sub(depth)
            .ok_or(SchemaError::LimitExceeded("max_depth"))?;
        let mut budget_limit = Some(*budget);
        visit_tree(value, 0, max_depth, &mut budget_limit, "max_evaluation_steps")?;
        if let Some(remaining) = budget_limit {
            *budget = remaining;
        }
        Ok(())
    }

    fn check_tree(self, value: &Value, mut remaining: Option<usize>) -> Result<(), SchemaError> {
        visit_tree(value, 0, self.max_depth, &mut remaining, "max_schema_nodes")
    }
}

fn visit_tree(
    value: &Value,
    depth: usize,
    max: usize,
    remaining: &mut Option<usize>,
    limit: &'static str,
) -> Result<(), SchemaError> {
    if depth > max {
        return Err(SchemaError::LimitExceeded("max_depth"));
    }
    if let Some(count) = remaining {
        *count = count.checked_sub(1).ok_or(SchemaError::LimitExceeded(limit))?;
    }
    if let Some(entries) = value.as_object() {
        for child in entries.values() {
            visit_tree(child, depth + 1, max, remaining, limit)?;
        }
    } else if let Some(items) = value.as_array() {
        for item in items {
            visit_tree(item, depth + 1, max, remaining, limit)?;
        }
    }
    Ok(())
}
