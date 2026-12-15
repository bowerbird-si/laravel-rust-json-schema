use crate::scalar;
use crate::storage::{Node, PROVIDED, Resources, index};
use crate::{
    CheckMode, ConstraintError as C, Draft, ErrorContext, JsonPointer, SchemaError, SchemaStorage,
    SecurityLimits, UriResolver, ValidationError, formats, pointer::append_property,
};
use base64::{Engine as _, engine::general_purpose};
use regex::Regex;
use serde::Deserialize as _;
use serde_json::{Number, Value};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Stateful validator corresponding to PHP's `JsonSchema\Validator`.
///
/// Each call to `validate` starts with a fresh error list. Registered resources persist.
#[derive(Default)]
pub struct Validator {
    storage: SchemaStorage,
    mode: CheckMode,
    dialect: Draft,
    errors: Vec<ValidationError>,
}

impl Validator {
    /// Creates a validator with PHP's default checking mode and offline schema storage.
    pub fn new() -> Self {
        Self::default()
    }

    /// Provides storage, like passing a configured PHP `Factory` to `Validator`.
    #[must_use]
    pub fn with_storage(mut self, storage: SchemaStorage) -> Self {
        self.storage = storage;
        self
    }

    /// Sets PHP's default `Factory` check mode.
    #[must_use]
    pub fn with_check_mode(mut self, mode: CheckMode) -> Self {
        self.mode = mode;
        self
    }

    /// Sets the strict-mode fallback, like PHP's `Factory::setDefaultDialect`.
    #[must_use]
    pub fn with_default_dialect(mut self, dialect: Draft) -> Self {
        self.dialect = dialect;
        self
    }

    /// Sets resource limits for validation and subsequent schema indexing.
    #[must_use]
    pub fn with_limits(mut self, limits: SecurityLimits) -> Self {
        self.storage.limits = limits;
        self
    }

    /// Checks and optionally mutates a JSON document, like PHP's `Validator::validate`.
    ///
    /// With no schema argument, the document's `$schema` may hold a schema or its URI.
    /// The returned mask identifies the contexts with assertion failures.
    pub fn validate(
        &mut self,
        value: &mut Value,
        schema: Option<&Value>,
        check_mode: Option<CheckMode>,
    ) -> Result<ErrorContext, SchemaError> {
        self.reset();
        let limits = self.storage.limits;
        let mode = check_mode.unwrap_or(self.mode);
        limits.check_instance(value)?;
        let schema = match schema {
            Some(schema) => {
                limits.check_schema(schema)?;
                schema.clone()
            }
            None => {
                let inline = value
                    .get("$schema")
                    .ok_or_else(|| SchemaError::InvalidArgument("no schema was supplied".into()))?;
                limits.check_schema(inline)?;
                if let Some(uri) = inline.as_str() {
                    serde_json::json!({ "$ref": uri })
                } else {
                    inline.clone()
                }
            }
        };
        let strict = mode.contains(CheckMode::STRICT);
        let (root, local) = index(PROVIDED, schema, strict.then_some(self.dialect), Some(!strict))?;
        self.evaluate_root(value, &root, &local, mode)
    }

    /// Checks a copy of a document against a schema added with PHP's `SchemaStorage::addSchema`.
    ///
    /// The registered schema retains its base URI for relative references. The entry
    /// URI must identify a registered resource, alias, or fragment.
    ///
    /// ```
    /// # use laravel_rust_json_schema_core::{SchemaStorage, Validator};
    /// # use serde_json::json;
    /// let mut storage = SchemaStorage::new();
    /// let uri = "https://example.test/quantity";
    /// storage.add_schema(uri, json!({"type": "integer"}))?;
    /// let mut validator = Validator::new().with_storage(storage);
    /// assert!(validator.check_ref(&json!(3), uri)?.is_empty());
    /// # Ok::<(), laravel_rust_json_schema_core::SchemaError>(())
    /// ```
    pub fn check_ref(&mut self, value: &Value, schema_uri: &str) -> Result<ErrorContext, SchemaError> {
        self.reset();
        self.storage.limits.check_instance(value)?;
        let root = self.storage.lookup_registered(schema_uri)?;
        self.storage.limits.check_schema(root.value())?;
        self.evaluate_root(&mut value.clone(), &root, &Resources::new(), self.mode)
    }

    fn evaluate_root(
        &mut self,
        value: &mut Value,
        root: &Node,
        local: &Resources,
        mode: CheckMode,
    ) -> Result<ErrorContext, SchemaError> {
        let mut evaluator = Evaluator {
            limits: self.storage.limits,
            storage: &mut self.storage,
            local,
            mode,
            context: ErrorContext::DOCUMENT_VALIDATION,
            state: EvaluationState {
                dialect: self.dialect,
                ..EvaluationState::default()
            },
        };
        if mode.contains(CheckMode::VALIDATE_SCHEMA) && root.value().is_object() {
            evaluator.validate_schema(root)?;
        }
        evaluator.eval(root, value)?;
        let mut seen = HashSet::new();
        self.errors = evaluator.state.errors;
        self.errors.retain(|error| seen.insert(error.clone()));
        Ok(self.error_mask())
    }

    /// Validates a copy of the input, providing an immutable Rust wrapper around PHP's `validate`.
    pub fn validate_immutable(
        &mut self,
        value: &Value,
        schema: &Value,
        check_mode: Option<CheckMode>,
    ) -> Result<ErrorContext, SchemaError> {
        self.reset();
        self.storage.limits.check_instance(value)?;
        self.validate(&mut value.clone(), Some(schema), check_mode)
    }

    /// Validates a document with the configured check mode, like PHP's `Validator::check`.
    pub fn check(&mut self, value: &Value, schema: &Value) -> Result<ErrorContext, SchemaError> {
        self.validate_immutable(value, schema, None)
    }

    /// Checks and coerces a document, like PHP's `Validator::coerce`.
    pub fn coerce(&mut self, value: &mut Value, schema: &Value) -> Result<ErrorContext, SchemaError> {
        self.validate(value, Some(schema), Some(CheckMode::COERCE_TYPES))
    }

    /// Tests whether the error list is empty, like PHP's `Validator::isValid`.
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }

    /// Returns PHP-style errors, like `Validator::getErrors`.
    pub fn errors(&self) -> &[ValidationError] {
        &self.errors
    }

    /// Returns errors matching any requested context, like PHP's `getErrors` with a mask.
    pub fn errors_for_context(&self, context: ErrorContext) -> Vec<&ValidationError> {
        self.errors
            .iter()
            .filter(|error| error.context.intersects(context))
            .collect()
    }

    /// Returns the number of errors, like PHP's `Validator::numErrors`.
    pub fn num_errors(&self) -> usize {
        self.errors.len()
    }

    /// Returns the union of error contexts, like PHP's `Validator::getErrorMask`.
    pub fn error_mask(&self) -> ErrorContext {
        self.errors
            .iter()
            .fold(ErrorContext::NONE, |mask, error| mask | error.context)
    }

    /// Clears errors, like PHP's `Validator::reset`.
    pub fn reset(&mut self) {
        self.errors.clear();
    }
}

#[derive(Default)]
struct Annotations {
    properties: HashSet<String>,
    items: HashSet<usize>,
}

impl Annotations {
    fn merge(&mut self, annotations: Self) {
        self.properties.extend(annotations.properties);
        self.items.extend(annotations.items);
    }
}

#[derive(Default)]
struct EvaluationState {
    errors: Vec<ValidationError>,
    path: Vec<String>,
    active: HashSet<(*const (), String, usize)>,
    steps: usize,
    depth: usize,
    hops: usize,
    probes: usize,
    defaults: usize,
    dialect: Draft,
    regexes: HashMap<String, Arc<Regex>>,
}

struct Evaluator<'a> {
    storage: &'a mut SchemaStorage,
    local: &'a Resources,
    limits: SecurityLimits,
    mode: CheckMode,
    context: ErrorContext,
    state: EvaluationState,
}

impl Evaluator<'_> {
    fn dialect(&self, node: &Node) -> Option<Draft> {
        self.mode
            .contains(CheckMode::STRICT)
            .then(|| node.dialect().unwrap_or(self.state.dialect))
    }

    fn emit(&mut self, constraint: C, message: impl Into<String>) -> Result<(), SchemaError> {
        let mut pointer = String::new();
        let mut property = String::new();
        for key in &self.state.path {
            pointer.push('/');
            pointer.push_str(&JsonPointer::encode(key).replace('%', "%25"));
            append_property(&mut property, key);
        }
        let error = ValidationError {
            property,
            pointer,
            message: message.into(),
            constraint,
            context: self.context,
        };
        if self.state.probes == 0 && self.mode.contains(CheckMode::EXCEPTIONS) {
            return Err(SchemaError::ValidationFailed(error));
        }
        if self.state.errors.len() >= self.limits.max_errors {
            return Err(SchemaError::LimitExceeded("max_errors"));
        }
        self.state.errors.push(error);
        Ok(())
    }

    fn at<T>(
        &mut self,
        key: &str,
        action: impl FnOnce(&mut Self) -> Result<T, SchemaError>,
    ) -> Result<T, SchemaError> {
        self.state.path.push(key.into());
        let result = action(self);
        self.state.path.pop();
        result
    }

    fn eval_child(
        &mut self,
        key: &str,
        node: &Node,
        value: &mut Value,
        defaulted: bool,
    ) -> Result<(), SchemaError> {
        self.state.defaults += usize::from(defaulted);
        let result = self.at(key, |this| this.eval(node, value));
        self.state.defaults -= usize::from(defaulted);
        result.map(|_| ())
    }

    fn step(&mut self) -> Result<(), SchemaError> {
        if self.state.steps >= self.limits.max_evaluation_steps {
            return Err(SchemaError::LimitExceeded("max_evaluation_steps"));
        }
        self.state.steps += 1;
        Ok(())
    }

    fn eval(&mut self, node: &Node, value: &mut Value) -> Result<Annotations, SchemaError> {
        self.step()?;
        if self.state.depth > self.limits.max_depth {
            return Err(SchemaError::LimitExceeded("max_depth"));
        }
        let (document, path) = node.identity();
        let key = (document, path.to_owned(), self.state.path.len());
        if !self.state.active.insert(key.clone()) {
            return Err(SchemaError::CyclicReference(format!("{}#{path}", node.base())));
        }
        self.state.depth += 1;
        let start = self.state.errors.len();
        let inherited = self.state.dialect;
        self.state.dialect = node.dialect().unwrap_or(inherited);
        let result = self.evaluate(node, value);
        self.state.dialect = inherited;
        self.state.depth -= 1;
        self.state.active.remove(&key);
        result.map(|notes| {
            if self.state.errors.len() == start {
                notes
            } else {
                Annotations::default()
            }
        })
    }

    fn target(&mut self, node: &Node, reference: &str) -> Result<Node, SchemaError> {
        let uri = UriResolver::resolve(reference, node.base())?;
        self.storage.lookup(&uri, self.local)
    }

    fn eval_ref(
        &mut self,
        node: &Node,
        value: &mut Value,
        reference: &str,
    ) -> Result<Annotations, SchemaError> {
        if self.state.hops >= self.limits.max_ref_hops {
            return Err(SchemaError::LimitExceeded("max_ref_hops"));
        }
        let target = self.target(node, reference)?;
        self.state.hops += 1;
        let result = self.eval(&target, value);
        self.state.hops -= 1;
        result
    }

    fn validate_schema(&mut self, root: &Node) -> Result<(), SchemaError> {
        let fallback = self.dialect(root).unwrap_or(Draft::Draft4);
        let mut local = Resources::new();
        let meta = match root.value().get("$schema") {
            Some(Value::String(uri)) => self.storage.lookup(uri, &local)?,
            Some(schema @ Value::Object(_)) => {
                let (meta, resources) = index(PROVIDED, schema.clone(), Some(fallback), None)?;
                local = resources;
                meta
            }
            _ => self.storage.lookup(fallback.without_fragment(), &local)?,
        };
        let mut schema = root.value().clone();
        let mut checker = Evaluator {
            storage: self.storage,
            local: &local,
            limits: self.limits,
            mode: (self.mode & (CheckMode::DISABLE_FORMAT | CheckMode::EXCEPTIONS)) | CheckMode::STRICT,
            context: ErrorContext::SCHEMA_VALIDATION,
            state: EvaluationState::default(),
        };
        let invalid = match checker.eval(&meta, &mut schema) {
            Ok(_) => !checker.state.errors.is_empty(),
            Err(SchemaError::ValidationFailed(error)) => {
                return Err(SchemaError::InvalidSchema(error.to_string()));
            }
            Err(error) => return Err(error),
        };
        if invalid {
            checker.emit(C::InvalidSchema, "Schema did not pass validation")?;
        }
        self.state.steps = checker.state.steps;
        self.state.errors = checker.state.errors;
        Ok(())
    }

    fn evaluate(&mut self, node: &Node, value: &mut Value) -> Result<Annotations, SchemaError> {
        let schema = node.value();
        if let Some(accept) = schema.as_bool() {
            if !accept {
                self.emit(C::False, "Boolean schema false")?;
            }
            return Ok(Annotations::default());
        }
        if !schema.is_object() {
            return Err(SchemaError::InvalidSchema(
                "expected an object or boolean subschema".into(),
            ));
        }
        let dialect = self.dialect(node);
        let legacy = matches!(dialect, None | Some(Draft::Draft3));
        let modern = dialect == Some(Draft::Draft2019_09);
        let mut notes = Annotations::default();
        if let Some(reference) = schema.get("$ref") {
            let reference = reference
                .as_str()
                .ok_or_else(|| SchemaError::InvalidArgument("$ref must be a string".into()))?;
            notes = self.eval_ref(node, value, reference)?;
            if !modern {
                return Ok(notes);
            }
        }
        if legacy {
            self.extends(node, value)?;
        }
        let type_cast_empty =
            self.mode.contains(CheckMode::TYPE_CAST) && value.as_array().is_some_and(Vec::is_empty);
        if type_cast_empty
            && schema.get("properties").is_some()
            && self.mode.contains(CheckMode::APPLY_DEFAULTS)
        {
            let mut object = Value::Object(serde_json::Map::new());
            let defaults = self.apply_defaults(node, &mut object)?;
            if !defaults.properties.is_empty() {
                *value = object;
                return self.evaluate_keywords(node, value, notes, defaults);
            }
        }
        let defaults = self.apply_defaults(node, value)?;
        self.evaluate_keywords(node, value, notes, defaults)
    }

    fn evaluate_keywords(
        &mut self,
        node: &Node,
        value: &mut Value,
        mut notes: Annotations,
        defaults: Defaults,
    ) -> Result<Annotations, SchemaError> {
        let schema = node.value();
        let dialect = self.dialect(node);
        let legacy = matches!(dialect, None | Some(Draft::Draft3));
        if let Some(types) = schema.get("type")
            && !self.type_matches(node, value, "type", types)?
        {
            self.emit(C::Type, type_message(value, types, dialect))?;
        }
        if legacy
            && let Some(types) = schema.get("disallow")
            && self.type_matches(node, value, "disallow", types)?
        {
            self.emit(C::Disallow, "Disallowed value was matched")?;
        }
        let type_cast_empty =
            self.mode.contains(CheckMode::TYPE_CAST) && value.as_array().is_some_and(Vec::is_empty);
        if value.is_object() || type_cast_empty {
            self.required(node, value)?;
            self.dependencies(node, value, &mut notes)?;
        }
        if dialect != Some(Draft::Draft3) {
            self.combinators(node, value, &mut notes)?;
        }
        if dialect.is_some_and(|draft| draft >= Draft::Draft7) {
            self.conditionals(node, value, &mut notes)?;
        }
        if let Some(items) = value.as_array_mut() {
            self.array(node, items, &defaults, &mut notes)?;
        }
        if let Some(properties) = value.as_object_mut() {
            self.object(node, properties, &defaults, &mut notes)?;
        } else if type_cast_empty {
            self.object(node, &mut serde_json::Map::new(), &defaults, &mut notes)?;
        }
        self.scalar(node, value)?;
        if dialect == Some(Draft::Draft2019_09) {
            self.unevaluated(node, value, &mut notes)?;
        }
        Ok(notes)
    }

    fn extends(&mut self, node: &Node, value: &mut Value) -> Result<(), SchemaError> {
        if let Some(extends) = node.value().get("extends") {
            if let Some(reference) = extends.as_str() {
                self.eval_ref(node, value, reference)?;
            } else if let Some(list) = extends.as_array() {
                for (index, item) in list.iter().enumerate() {
                    if let Some(reference) = item.as_str() {
                        self.eval_ref(node, value, reference)?;
                    } else {
                        self.eval(&node.child(&["extends", &index.to_string()]), value)?;
                    }
                }
            } else {
                self.eval(&node.child(&["extends"]), value)?;
            }
        }
        Ok(())
    }

    fn type_matches(
        &mut self,
        node: &Node,
        value: &mut Value,
        key: &str,
        types: &Value,
    ) -> Result<bool, SchemaError> {
        let options = types
            .as_array()
            .map_or_else(|| std::slice::from_ref(types), Vec::as_slice);
        let coercion = self.mode.contains(CheckMode::COERCE_TYPES);
        let early = coercion && self.mode.contains(CheckMode::EARLY_COERCE);
        let dialect = self.dialect(node).unwrap_or(Draft::Draft4);
        for convert in [early, !early] {
            if convert && !coercion {
                continue;
            }
            for (index, option) in options.iter().enumerate() {
                if let Some(kind) = option.as_str() {
                    if scalar::matches_type(value, kind, dialect, self.mode)? {
                        return Ok(true);
                    }
                    if convert
                        && let Some(converted) = scalar::coerce(value, kind)
                        && scalar::matches_type(&converted, kind, dialect, self.mode)?
                    {
                        *value = converted;
                        return Ok(true);
                    }
                } else if option.is_object() || option.is_boolean() {
                    let child = if types.is_array() {
                        node.child(&[key, &index.to_string()])
                    } else {
                        node.child(&[key])
                    };
                    if let Some((_, replacement)) = self.probe(&child, value)? {
                        if let Some(replacement) = replacement {
                            *value = replacement;
                        }
                        return Ok(true);
                    }
                } else if !self.mode.contains(CheckMode::VALIDATE_SCHEMA) {
                    return Err(SchemaError::InvalidArgument(
                        "type must be a string, schema, or union".into(),
                    ));
                }
            }
        }
        Ok(false)
    }

    fn probe(
        &mut self,
        node: &Node,
        value: &mut Value,
    ) -> Result<Option<(Annotations, Option<Value>)>, SchemaError> {
        let start = self.state.errors.len();
        let mut candidate = self.candidate(value)?;
        self.state.probes += 1;
        let result = self.eval(node, candidate.as_mut().unwrap_or(value));
        self.state.probes -= 1;
        let matched = self.state.errors.len() == start;
        self.state.errors.truncate(start);
        result.map(|notes| matched.then_some((notes, candidate)))
    }

    fn candidate(&mut self, value: &Value) -> Result<Option<Value>, SchemaError> {
        if self
            .mode
            .intersects(CheckMode::APPLY_DEFAULTS | CheckMode::COERCE_TYPES)
        {
            self.charge_copy(value, self.state.path.len())?;
            Ok(Some(value.clone()))
        } else {
            Ok(None)
        }
    }

    fn charge_copy(&mut self, value: &Value, depth: usize) -> Result<(), SchemaError> {
        let mut remaining = self.limits.max_evaluation_steps - self.state.steps;
        self.limits.check_copy(value, depth, &mut remaining)?;
        self.state.steps = self.limits.max_evaluation_steps - remaining;
        Ok(())
    }

    fn combinators(
        &mut self,
        node: &Node,
        value: &mut Value,
        notes: &mut Annotations,
    ) -> Result<(), SchemaError> {
        let schema = node.value();
        if let Some(all_of) = schema.get("allOf").and_then(Value::as_array) {
            let start = self.state.errors.len();
            let modern = self.dialect(node).is_some_and(|draft| draft >= Draft::Draft6);
            for index in 0..all_of.len() {
                let before_branch = self.state.errors.len();
                notes.merge(self.eval(&node.child(&["allOf", &index.to_string()]), value)?);
                if modern && self.state.errors.len() != before_branch {
                    self.emit(C::AllOf, "Failed to match all schemas")?;
                    self.state.errors[before_branch..].rotate_right(1);
                }
            }
            if !modern && self.state.errors.len() != start {
                self.emit(C::AllOf, "Failed to match all schemas")?;
            }
        }
        for (keyword, constraint, exact) in [("anyOf", C::AnyOf, false), ("oneOf", C::OneOf, true)] {
            if let Some(branches) = schema.get(keyword).and_then(Value::as_array) {
                self.alternatives(node, value, notes, (keyword, constraint, exact), branches.len())?;
            }
        }
        if schema.get("not").is_some() && self.probe(&node.child(&["not"]), value)?.is_some() {
            self.emit(C::Not, "Matched a schema which it should not")?;
        }
        Ok(())
    }

    fn alternatives(
        &mut self,
        node: &Node,
        value: &mut Value,
        notes: &mut Annotations,
        rule: (&str, C, bool),
        count: usize,
    ) -> Result<(), SchemaError> {
        let (keyword, constraint, exact) = rule;
        let exceptions = self.mode.contains(CheckMode::EXCEPTIONS);
        let start = self.state.errors.len();
        let mut matches = 0;
        let mut replacement = None;
        let mut annotations = Annotations::default();
        for index in 0..count {
            let branch_start = self.state.errors.len();
            let mut candidate = self.candidate(value)?;
            self.state.probes += 1;
            let result = self.eval(
                &node.child(&[keyword, &index.to_string()]),
                candidate.as_mut().unwrap_or(value),
            );
            self.state.probes -= 1;
            let evaluated = result?;
            if self.state.errors.len() == branch_start {
                matches += 1;
                annotations.merge(evaluated);
                if matches == 1 {
                    replacement = candidate;
                }
                if !exact && self.dialect(node) != Some(Draft::Draft2019_09) {
                    break;
                }
            } else if exceptions {
                self.state.errors.truncate(branch_start);
            }
        }
        if matches > 0 && (!exact || matches == 1) {
            self.state.errors.truncate(start);
            notes.merge(annotations);
            if let Some(replacement) = replacement {
                *value = replacement;
            }
        } else {
            self.emit(
                constraint,
                if exact {
                    "Failed to match exactly one schema"
                } else {
                    "Failed to match at least one schema"
                },
            )?;
        }
        Ok(())
    }

    fn conditionals(
        &mut self,
        node: &Node,
        value: &mut Value,
        notes: &mut Annotations,
    ) -> Result<(), SchemaError> {
        if node.value().get("if").is_some() {
            let matched = self.probe(&node.child(&["if"]), value)?;
            let branch = if let Some((condition_notes, _)) = matched {
                notes.merge(condition_notes);
                "then"
            } else {
                "else"
            };
            if node.value().get(branch).is_some() {
                notes.merge(self.eval(&node.child(&[branch]), value)?);
            }
        }
        Ok(())
    }
}

fn type_message(value: &Value, types: &Value, dialect: Option<Draft>) -> String {
    let found = match value {
        Value::Null => "Null",
        Value::Bool(_) => "Boolean",
        Value::Number(number) if number.is_i64() => "Integer",
        Value::Number(_) => "Number",
        Value::String(_) => "String",
        Value::Array(_) => "Array",
        Value::Object(_) => "Object",
    };
    let wording = |kind: &str| {
        if dialect.is_some_and(|draft| draft >= Draft::Draft7) {
            kind.to_owned()
        } else {
            let article = if kind.starts_with(['a', 'e', 'i', 'o', 'u']) {
                "an"
            } else {
                "a"
            };
            format!("{article} {kind}")
        }
    };
    let wanted = match types {
        Value::String(kind) => wording(kind),
        Value::Array(options) => options
            .iter()
            .filter_map(Value::as_str)
            .map(wording)
            .collect::<Vec<_>>()
            .join(" or "),
        _ => "different value".into(),
    };
    format!("{found} value found, but {wanted} is required")
}

#[derive(Default)]
struct Defaults {
    properties: HashSet<String>,
    items: HashSet<usize>,
}

impl Evaluator<'_> {
    fn default_for(&mut self, mut node: Node) -> Result<Option<Value>, SchemaError> {
        let mut visited = Vec::new();
        loop {
            self.step()?;
            if self.dialect(&node) == Some(Draft::Draft2019_09)
                && let Some(value) = node.value().get("default")
            {
                self.charge_copy(value, self.state.path.len() + 1)?;
                return Ok(Some(value.clone()));
            }
            let Some(reference) = node.value().get("$ref").and_then(Value::as_str) else {
                return if let Some(value) = node.value().get("default") {
                    self.charge_copy(value, self.state.path.len() + 1)?;
                    Ok(Some(value.clone()))
                } else {
                    Ok(None)
                };
            };
            if self.state.hops + visited.len() >= self.limits.max_ref_hops {
                return Err(SchemaError::LimitExceeded("max_ref_hops"));
            }
            if visited
                .iter()
                .any(|previous: &Node| previous.identity() == node.identity())
            {
                return Err(SchemaError::CyclicReference(reference.into()));
            }
            let target = self.target(&node, reference)?;
            visited.push(node);
            node = target;
        }
    }

    fn apply_defaults(&mut self, node: &Node, value: &mut Value) -> Result<Defaults, SchemaError> {
        let mut defaults = Defaults::default();
        if self.state.defaults != 0 || !self.mode.contains(CheckMode::APPLY_DEFAULTS) {
            return Ok(defaults);
        }
        let schema = node.value();
        let required_only = self.mode.contains(CheckMode::ONLY_REQUIRED_DEFAULTS);
        if let Some(properties) = value.as_object_mut()
            && let Some(definitions) = schema.get("properties").and_then(Value::as_object)
        {
            for (key, definition) in definitions {
                if properties.contains_key(key)
                    || required_only && !property_required(schema, key, definition)
                {
                    continue;
                }
                if let Some(default) = self.default_for(node.child(&["properties", key]))? {
                    properties.insert(key.clone(), default);
                    defaults.properties.insert(key.clone());
                }
            }
        }
        if let Some(items) = value.as_array_mut()
            && let Some(item_schema) = schema.get("items")
        {
            let minimum = schema.get("minItems").and_then(Value::as_u64).unwrap_or(0);
            let goal = item_schema
                .as_array()
                .map_or_else(|| usize::try_from(minimum).unwrap_or(usize::MAX), Vec::len);
            while items.len() < goal {
                let index = items.len();
                let child = if item_schema.is_array() {
                    node.child(&["items", &index.to_string()])
                } else {
                    node.child(&["items"])
                };
                if required_only && child.value().get("required").and_then(Value::as_bool) != Some(true) {
                    break;
                }
                let Some(default) = self.default_for(child)? else {
                    break;
                };
                items.push(default);
                defaults.items.insert(index);
            }
        }
        Ok(defaults)
    }

    fn required(&mut self, node: &Node, value: &Value) -> Result<(), SchemaError> {
        let schema = node.value();
        let dialect = self.dialect(node);
        if dialect != Some(Draft::Draft3)
            && let Some(required) = schema.get("required").and_then(Value::as_array)
        {
            for name in required.iter().filter_map(Value::as_str) {
                if value.get(name).is_none() {
                    self.at(name, |this| {
                        this.emit(C::Required, format!("The property {name} is required"))
                    })?;
                }
            }
        }
        if matches!(dialect, None | Some(Draft::Draft3))
            && let Some(properties) = schema.get("properties").and_then(Value::as_object)
        {
            for (name, definition) in properties {
                if definition.get("required") == Some(&Value::Bool(true)) && value.get(name).is_none() {
                    self.at(name, |this| {
                        this.emit(C::Required, format!("The property {name} is required"))
                    })?;
                }
            }
        }
        Ok(())
    }

    fn dependencies(
        &mut self,
        node: &Node,
        value: &mut Value,
        notes: &mut Annotations,
    ) -> Result<(), SchemaError> {
        let schema = node.value();
        let modern = self.dialect(node) == Some(Draft::Draft2019_09);
        for keyword in ["dependencies", "dependentRequired", "dependentSchemas"] {
            if keyword != "dependencies" && !modern {
                continue;
            }
            if let Some(dependencies) = schema.get(keyword).and_then(Value::as_object) {
                for (key, rule) in dependencies {
                    if value.get(key).is_none() {
                        continue;
                    }
                    if rule.is_object() || rule.is_boolean() {
                        notes.merge(self.eval(&node.child(&[keyword, key]), value)?);
                    } else {
                        let needed = rule
                            .as_array()
                            .map_or_else(|| std::slice::from_ref(rule), Vec::as_slice);
                        for name in needed.iter().filter_map(Value::as_str) {
                            if value.get(name).is_none() {
                                self.emit(
                                    C::Dependencies,
                                    format!("The property {key} depends on {name}, which is missing"),
                                )?;
                            }
                        }
                    }
                }
            }
        }
        if matches!(self.dialect(node), None | Some(Draft::Draft3))
            && let Some(properties) = schema.get("properties").and_then(Value::as_object)
        {
            for (key, child) in properties {
                if let Some(requirement) = child.get("requires").and_then(Value::as_str)
                    && value.get(key).is_some()
                    && value.get(requirement).is_none()
                {
                    self.emit(
                        C::Requires,
                        format!(
                            "The presence of the property {key} requires that {requirement} also be present"
                        ),
                    )?;
                }
            }
        }
        Ok(())
    }

    fn regex(&mut self, pattern: &str) -> Result<Arc<Regex>, SchemaError> {
        if let Some(regex) = self.state.regexes.get(pattern) {
            return Ok(Arc::clone(regex));
        }
        let regex = Arc::new(formats::compile(pattern, self.limits)?);
        if self.state.regexes.len() >= 16 {
            self.state.regexes.clear();
        }
        self.state.regexes.insert(pattern.into(), Arc::clone(&regex));
        Ok(regex)
    }

    fn object(
        &mut self,
        node: &Node,
        properties: &mut serde_json::Map<String, Value>,
        defaults: &Defaults,
        notes: &mut Annotations,
    ) -> Result<(), SchemaError> {
        let schema = node.value();
        let dialect = self.dialect(node);
        let mut covered = HashSet::new();
        if let Some(definitions) = schema.get("properties").and_then(Value::as_object) {
            for key in definitions.keys() {
                if let Some(value) = properties.get_mut(key) {
                    self.eval_child(
                        key,
                        &node.child(&["properties", key]),
                        value,
                        defaults.properties.contains(key),
                    )?;
                    covered.insert(key.clone());
                }
            }
        }
        if let Some(patterns) = schema.get("patternProperties").and_then(Value::as_object) {
            for pattern in patterns.keys() {
                let regex = self.regex(pattern)?;
                let child = node.child(&["patternProperties", pattern]);
                for (key, value) in &mut *properties {
                    self.step()?;
                    if regex.is_match(key) {
                        self.eval_child(key, &child, value, defaults.properties.contains(key))?;
                        covered.insert(key.clone());
                    }
                }
            }
        }
        if let Some(extra) = schema.get("additionalProperties") {
            let child = node.child(&["additionalProperties"]);
            for (key, value) in properties.iter_mut() {
                if covered.contains(key) {
                    continue;
                }
                if extra == &Value::Bool(false) {
                    self.emit(C::AdditionalProp, format!("The property {key} is not defined and the definition does not allow additional properties"))?;
                } else {
                    self.eval_child(key, &child, value, defaults.properties.contains(key))?;
                }
                notes.properties.insert(key.clone());
            }
        }
        notes.properties.extend(covered);
        if dialect != Some(Draft::Draft3) {
            for err in scalar::size_errors(
                schema,
                properties.len(),
                ("minProperties", C::MinProperties),
                ("maxProperties", C::MaxProperties),
            )
            .into_iter()
            .flatten()
            {
                let (bound, keyword) = if err == C::MinProperties {
                    ("minimum", "minProperties")
                } else {
                    ("maximum", "maxProperties")
                };
                self.emit(
                    err,
                    format!("Must contain a {bound} of {} properties", schema[keyword]),
                )?;
            }
        }
        if matches!(
            dialect,
            None | Some(Draft::Draft6 | Draft::Draft7 | Draft::Draft2019_09)
        ) && let Some(rule) = schema.get("propertyNames")
        {
            let child = node.child(&["propertyNames"]);
            for key in properties.keys() {
                let mut name = Value::String(key.clone());
                let matched = self.at(key, |this| this.probe(&child, &mut name))?;
                if matched.is_none() {
                    self.emit(C::PropertyNames, format!("Property name {rule} is invalid"))?;
                }
            }
        }
        Ok(())
    }

    fn array(
        &mut self,
        node: &Node,
        items: &mut [Value],
        defaults: &Defaults,
        notes: &mut Annotations,
    ) -> Result<(), SchemaError> {
        let schema = node.value();
        let dialect = self.dialect(node);
        if let Some(rules) = schema.get("items") {
            let mut denied = false;
            for (index, item) in items.iter_mut().enumerate() {
                let index_string = index.to_string();
                let child = if let Some(tuple) = rules.as_array() {
                    if index < tuple.len() {
                        node.child(&["items", &index_string])
                    } else if let Some(extra) = schema.get("additionalItems") {
                        if extra == &Value::Bool(false) {
                            if !denied {
                                self.emit(C::AdditionalItems, format!("The item at index {index} is not defined and the definition does not allow additional items"))?;
                                denied = true;
                            }
                            continue;
                        }
                        node.child(&["additionalItems"])
                    } else {
                        continue;
                    }
                } else {
                    node.child(&["items"])
                };
                self.eval_child(&index_string, &child, item, defaults.items.contains(&index))?;
                notes.items.insert(index);
            }
        }
        for err in scalar::size_errors(
            schema,
            items.len(),
            ("minItems", C::MinItems),
            ("maxItems", C::MaxItems),
        )
        .into_iter()
        .flatten()
        {
            let (bound, keyword) = if err == C::MinItems {
                ("minimum", "minItems")
            } else {
                ("maximum", "maxItems")
            };
            self.emit(
                err,
                format!(
                    "There must be a {bound} of {} items in the array, {} found",
                    schema[keyword],
                    items.len()
                ),
            )?;
        }
        if schema.get("uniqueItems") == Some(&Value::Bool(true)) && !scalar::unique(items) {
            self.emit(C::UniqueItems, "There are no duplicates allowed in the array")?;
        }
        if matches!(
            dialect,
            None | Some(Draft::Draft6 | Draft::Draft7 | Draft::Draft2019_09)
        ) && schema.get("contains").is_some()
        {
            let modern = dialect == Some(Draft::Draft2019_09);
            let child = node.child(&["contains"]);
            let mut matched = 0u64;
            for (index, item) in items.iter_mut().enumerate() {
                if self
                    .at(&index.to_string(), |this| this.probe(&child, item))?
                    .is_some()
                {
                    matched += 1;
                    if !modern {
                        break;
                    }
                }
            }
            let count = Number::from(matched);
            let min = if modern {
                schema.get("minContains").and_then(Value::as_number)
            } else {
                None
            };
            let max = if modern {
                schema.get("maxContains").and_then(Value::as_number)
            } else {
                None
            };
            if scalar::compare(&count, min.unwrap_or(&Number::from(1))).is_lt() {
                if modern {
                    let min = min.cloned().unwrap_or_else(|| Number::from(1));
                    self.emit(
                        C::MinContains,
                        format!("There must be a minimum of {min} valid items in the array, {count} found"),
                    )?;
                } else {
                    self.emit(C::Contains, "Does not have a value valid to contains schema")?;
                }
            } else if let Some(max) = max.filter(|max| scalar::compare(&count, max).is_gt()) {
                self.emit(
                    C::MaxContains,
                    format!("There must be a maximum of {max} valid items in the array, {count} found"),
                )?;
            }
        }
        Ok(())
    }

    fn unevaluated(
        &mut self,
        node: &Node,
        value: &mut Value,
        notes: &mut Annotations,
    ) -> Result<(), SchemaError> {
        if let Some(properties) = value.as_object_mut()
            && let Some(rule) = node.value().get("unevaluatedProperties")
        {
            let child = node.child(&["unevaluatedProperties"]);
            for (key, value) in properties {
                if notes.properties.insert(key.clone()) {
                    if rule == &Value::Bool(false) {
                        self.at(key, |this| this.emit(C::UnevaluatedProperties, format!("The property {key} is not evaluated and the definition does not allow unevaluated properties")))?;
                    } else {
                        self.eval_child(key, &child, value, false)?;
                    }
                }
            }
        }
        if let Some(items) = value.as_array_mut()
            && let Some(rule) = node.value().get("unevaluatedItems")
        {
            let child = node.child(&["unevaluatedItems"]);
            for (index, value) in items.iter_mut().enumerate() {
                if notes.items.insert(index) {
                    let key = index.to_string();
                    if rule == &Value::Bool(false) {
                        self.at(&key, |this| this.emit(C::UnevaluatedItems, format!("The item at index {index} is not evaluated and the definition does not allow unevaluated items")))?;
                    } else {
                        self.eval_child(&key, &child, value, false)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn scalar(&mut self, node: &Node, value: &Value) -> Result<(), SchemaError> {
        let schema = node.value();
        let dialect = self.dialect(node);
        if let Some(text) = value.as_str() {
            for err in scalar::size_errors(
                schema,
                text.chars().count(),
                ("minLength", C::MinLength),
                ("maxLength", C::MaxLength),
            )
            .into_iter()
            .flatten()
            {
                let (limit, keyword) = if err == C::MinLength {
                    ("least", "minLength")
                } else {
                    ("most", "maxLength")
                };
                self.emit(
                    err,
                    format!("Must be at {limit} {} characters long", schema[keyword]),
                )?;
            }
            if let Some(pattern) = schema.get("pattern").and_then(Value::as_str)
                && !self.regex(pattern)?.is_match(text)
            {
                self.emit(C::Pattern, format!("Does not match the regex pattern {pattern}"))?;
            }
            if dialect == Some(Draft::Draft7) {
                self.content(schema, text)?;
            }
        }
        if let Some(number) = value.as_number() {
            self.number(schema, number, dialect)?;
        } else if dialect.is_none()
            && let Some(number) = value.as_str().and_then(|text| text.trim().parse::<Number>().ok())
        {
            self.number(schema, &number, dialect)?;
        }
        if !self.mode.contains(CheckMode::DISABLE_FORMAT)
            && let Some(format) = schema.get("format").and_then(Value::as_str)
            && let Some(error) = formats::check(value, format, dialect, self.limits)?
        {
            self.emit(error, format!("Value is not a valid {format}"))?;
        }
        if let Some(choices) = schema.get("enum").and_then(Value::as_array)
            && !choices.iter().any(|choice| scalar::equal(choice, value))
        {
            self.emit(
                C::Enum,
                format!("Does not have a value in the enumeration {}", schema["enum"]),
            )?;
        }
        if matches!(
            dialect,
            None | Some(Draft::Draft6 | Draft::Draft7 | Draft::Draft2019_09)
        ) && let Some(expected) = schema.get("const")
            && !scalar::equal(expected, value)
        {
            self.emit(C::Const, format!("Does not have a value equal to {expected}"))?;
        }
        Ok(())
    }

    fn number(&mut self, schema: &Value, number: &Number, dialect: Option<Draft>) -> Result<(), SchemaError> {
        for (bound, exclusive, inclusive_error, exclusive_error, missing_error, comparison, wording) in [
            (
                "minimum",
                "exclusiveMinimum",
                C::Minimum,
                C::ExclusiveMinimum,
                C::MissingMinimum,
                Ordering::Less,
                "greater",
            ),
            (
                "maximum",
                "exclusiveMaximum",
                C::Maximum,
                C::ExclusiveMaximum,
                C::MissingMaximum,
                Ordering::Greater,
                "less",
            ),
        ] {
            let inclusive = schema.get(bound).and_then(Value::as_number);
            let exclusion = schema.get(exclusive);
            let numeric = dialect.is_some_and(|draft| draft >= Draft::Draft6);
            let boolean = !numeric && exclusion.and_then(Value::as_bool) == Some(true);
            if let Some(limit) = inclusive {
                let order = scalar::compare(number, limit);
                if boolean && (order == Ordering::Equal || order == comparison) {
                    self.emit(
                        exclusive_error,
                        format!("Must have a {bound} value {wording} than {limit}"),
                    )?;
                } else if order == comparison {
                    self.emit(
                        inclusive_error,
                        format!("Must have a {bound} value {wording} than or equal to {limit}"),
                    )?;
                }
            } else if boolean && dialect.is_none() {
                self.emit(missing_error, format!("The {bound} keyword is missing"))?;
            }
            if numeric && let Some(limit) = exclusion.and_then(Value::as_number) {
                let order = scalar::compare(number, limit);
                if order == comparison || order == Ordering::Equal {
                    self.emit(
                        exclusive_error,
                        format!("Must have a {bound} value {wording} than {limit}"),
                    )?;
                }
            }
        }
        for (keyword, constraint, active) in [
            (
                "divisibleBy",
                C::DivisibleBy,
                matches!(dialect, None | Some(Draft::Draft3)),
            ),
            ("multipleOf", C::MultipleOf, dialect != Some(Draft::Draft3)),
        ] {
            if active
                && let Some(divisor) = schema.get(keyword).and_then(Value::as_number)
                && !scalar::multiple_of(number, divisor)
            {
                let message = if constraint == C::DivisibleBy {
                    format!("Is not divisible by {divisor}")
                } else {
                    format!("Must be a multiple of {divisor}")
                };
                self.emit(constraint, message)?;
            }
        }
        Ok(())
    }

    fn content(&mut self, schema: &Value, value: &str) -> Result<(), SchemaError> {
        let encoding = schema.get("contentEncoding").and_then(Value::as_str);
        let decoded;
        let bytes = match encoding {
            Some("base64") => {
                let engine = general_purpose::GeneralPurpose::new(
                    &base64::alphabet::STANDARD,
                    general_purpose::GeneralPurposeConfig::new()
                        .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent)
                        .with_decode_allow_trailing_bits(true),
                );
                let compact: Vec<_> = value.bytes().filter(|byte| !byte.is_ascii_whitespace()).collect();
                match engine.decode(compact) {
                    Ok(bytes) => {
                        decoded = bytes;
                        decoded.as_slice()
                    }
                    Err(_) => {
                        return self.emit(C::ContentEncoding, "Value is not valid with content encoding");
                    }
                }
            }
            Some(_) => return Ok(()),
            None => value.as_bytes(),
        };
        if schema.get("contentMediaType").and_then(Value::as_str) == Some("application/json") {
            let mut deserializer = serde_json::Deserializer::from_slice(bytes);
            if serde::de::IgnoredAny::deserialize(&mut deserializer).is_err() || deserializer.end().is_err() {
                self.emit(C::ContentMediaType, "Value is not valid with content media type")?;
            }
        }
        Ok(())
    }
}

fn property_required(schema: &Value, name: &str, definition: &Value) -> bool {
    definition.get("required") == Some(&Value::Bool(true))
        || schema
            .get("required")
            .and_then(Value::as_array)
            .is_some_and(|required| required.iter().any(|value| value.as_str() == Some(name)))
}
