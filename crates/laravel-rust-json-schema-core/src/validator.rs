use crate::scalar;
use crate::storage::{Node, PROVIDED, Resources, index, strict_dialect, value_bytes, visit_tree};
use crate::{
    CheckMode, ConstraintError as C, Draft, ErrorContext, JsonPointer, SchemaError, SchemaStorage,
    SecurityLimits, UriResolver, ValidationError, formats, pointer::append_property,
};
use base64::{Engine as _, engine::general_purpose};
use regex::Regex;
use serde_json::{Number, Value};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt::{self, Write as _};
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
    last_failed: bool,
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
        self.storage = self.storage.with_limits(limits);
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
        let result = self
            .storage
            .limits
            .check_instance(value)
            .and_then(|()| self.validate_inner(value, schema, check_mode));
        self.last_failed = result.is_err();
        result
    }

    fn validate_inner(
        &mut self,
        value: &mut Value,
        schema: Option<&Value>,
        check_mode: Option<CheckMode>,
    ) -> Result<ErrorContext, SchemaError> {
        let limits = self.storage.limits;
        let mode = check_mode.unwrap_or(self.mode);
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
        let (root, local) = index(
            PROVIDED,
            schema,
            strict.then_some(self.dialect),
            Some(!strict),
            limits,
        )?;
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
        let result = (|| {
            self.storage.limits.check_instance(value)?;
            let root = self.storage.lookup_registered(schema_uri)?;
            self.storage.limits.check_schema(root.value())?;
            self.evaluate_root(&mut value.clone(), &root, &Resources::new(), self.mode)
        })();
        self.last_failed = result.is_err();
        result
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
        if mode.contains(CheckMode::STRICT)
            && let Some(msg) = root.document_strict_error()
        {
            return Err(SchemaError::InvalidSchema(msg.into()));
        }
        if mode.contains(CheckMode::VALIDATE_SCHEMA) {
            evaluator.validate_schema_chain(root)?;
        }
        evaluator.eval(root, value)?;
        let mut errors = evaluator.state.schema_errors;
        errors.append(&mut evaluator.state.errors);
        self.errors = errors;
        let mut seen = HashSet::new();
        let mut keep = self
            .errors
            .iter()
            .map(|error| seen.insert(error))
            .collect::<Vec<_>>()
            .into_iter();
        self.errors.retain(|_| keep.next() == Some(true));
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
        let result = (|| {
            self.storage.limits.check_instance(value)?;
            self.validate_inner(&mut value.clone(), Some(schema), check_mode)
        })();
        self.last_failed = result.is_err();
        result
    }

    /// Validates a document with the configured check mode, like PHP's `Validator::check`.
    pub fn check(&mut self, value: &Value, schema: &Value) -> Result<ErrorContext, SchemaError> {
        self.validate_immutable(value, schema, None)
    }

    /// Checks and coerces a document, like PHP's `Validator::coerce`.
    pub fn coerce(&mut self, value: &mut Value, schema: &Value) -> Result<ErrorContext, SchemaError> {
        self.validate(value, Some(schema), Some(self.mode | CheckMode::COERCE_TYPES))
    }

    /// Reports validity like PHP's `Validator::isValid`.
    ///
    /// An operational error or validation exception makes this return false even if there
    /// are no retained diagnostics. A successful validation or `reset` clears that failure.
    pub fn is_valid(&self) -> bool {
        !self.last_failed && self.errors.is_empty()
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
        self.last_failed = false;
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
    schema_errors: Vec<ValidationError>,
    path: Vec<String>,
    active: HashSet<(*const (), String, usize)>,
    steps: usize,
    depth: usize,
    hops: usize,
    defaults: usize,
    copied_bytes: usize,
    diagnostic_bytes: usize,
    regex_compilations: usize,
    dialect: Draft,
    regexes: HashMap<String, Arc<Regex>>,
    validated_docs: HashSet<*const ()>,
    validated_fragments: HashSet<(*const (), String)>,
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

    fn emit(&mut self, constraint: C, message: impl fmt::Display) -> Result<(), SchemaError> {
        let limit = self.limits.max_errors.saturating_mul(1024);
        let mut remaining = limit.saturating_sub(self.state.diagnostic_bytes);
        let mut pointer = String::new();
        let mut property = String::new();
        for key in &self.state.path {
            if key.len() > remaining {
                return Err(SchemaError::LimitExceeded("max_diagnostic_bytes"));
            }
            pointer.push('/');
            pointer.push_str(&JsonPointer::encode(key).replace('%', "%25"));
            append_property(&mut property, key);
            remaining = limit
                .saturating_sub(self.state.diagnostic_bytes)
                .checked_sub(pointer.len().saturating_add(property.len()))
                .ok_or(SchemaError::LimitExceeded("max_diagnostic_bytes"))?;
        }
        let error = ValidationError {
            property,
            pointer,
            message: bounded_message(message),
            constraint,
            context: self.context,
        };
        if error.message.len() > remaining {
            return Err(SchemaError::LimitExceeded("max_diagnostic_bytes"));
        }
        if self.mode.contains(CheckMode::EXCEPTIONS) {
            return Err(SchemaError::ValidationFailed(error));
        }
        if self.state.errors.len() + self.state.schema_errors.len() >= self.limits.max_errors {
            return Err(SchemaError::LimitExceeded("max_errors"));
        }
        self.state.diagnostic_bytes += diagnostic_bytes(&error);
        self.state.errors.push(error);
        Ok(())
    }

    fn truncate_errors(&mut self, start: usize) {
        for error in self.state.errors.drain(start..) {
            self.state.diagnostic_bytes -= diagnostic_bytes(&error);
        }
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
        self.charge_steps(1)
    }

    fn charge_steps(&mut self, amount: usize) -> Result<(), SchemaError> {
        self.state.steps = self
            .state
            .steps
            .checked_add(amount)
            .filter(|steps| *steps <= self.limits.max_evaluation_steps)
            .ok_or(SchemaError::LimitExceeded("max_evaluation_steps"))?;
        Ok(())
    }

    fn charge_value(&mut self, value: &Value) -> Result<(), SchemaError> {
        visit_tree(value, 0, self.limits.max_depth, &mut |node| {
            self.charge_steps(1 + value_bytes(node).div_ceil(256))
        })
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
        self.storage.lookup(&uri, node.local_scope(self.local))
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
        if self.mode.contains(CheckMode::STRICT)
            && let Some(msg) = target.document_strict_error()
        {
            return Err(SchemaError::InvalidSchema(msg.into()));
        }
        if self.mode.contains(CheckMode::VALIDATE_SCHEMA) {
            let fallback = self.dialect(node).unwrap_or(self.state.dialect);
            self.validate_target_once(&target, fallback)?;
        }
        self.state.hops += 1;
        let result = self.eval(&target, value);
        self.state.hops -= 1;
        result
    }

    fn validate_target_once(&mut self, node: &Node, fallback: Draft) -> Result<Draft, SchemaError> {
        let doc_ptr = node.document_ptr();
        let mut draft = node.dialect().unwrap_or(fallback);
        if self.state.validated_docs.insert(doc_ptr) {
            draft = self.validate_schema(&node.root(), fallback)?;
        }
        if !node.is_root() {
            let key = (doc_ptr, node.identity().1.to_owned());
            if self.state.validated_fragments.insert(key) {
                draft = self.validate_schema(node, draft)?;
            }
        }
        Ok(draft)
    }

    fn validate_schema_chain(&mut self, root: &Node) -> Result<(), SchemaError> {
        let mut node = root.clone();
        let mut chain: Vec<Node> = Vec::new();
        let mut dialect = self.state.dialect;
        loop {
            dialect = self.validate_target_once(&node, dialect)?;
            let Some(reference) = node.value().get("$ref").and_then(Value::as_str) else {
                return Ok(());
            };
            if chain.len() >= self.limits.max_ref_hops {
                return Err(SchemaError::LimitExceeded("max_ref_hops"));
            }
            if chain
                .iter()
                .any(|previous| previous.identity() == node.identity())
            {
                return Err(SchemaError::CyclicReference(reference.into()));
            }
            let target = self.target(&node, reference)?;
            chain.push(node);
            node = target;
        }
    }

    fn validate_schema(&mut self, root: &Node, fallback: Draft) -> Result<Draft, SchemaError> {
        let draft = match root.value().get("$schema") {
            Some(value) => value
                .as_str()
                .and_then(Draft::from_uri)
                .ok_or_else(|| SchemaError::InvalidSchema("unsupported or invalid $schema dialect".into()))?,
            None => root.dialect().unwrap_or(fallback),
        };
        // This lookup is reserved for embedded resources, including their nested references.
        let meta = self.storage.lookup(draft.without_fragment(), None)?;
        let mut schema = root.value().clone();
        let saved_path = std::mem::take(&mut self.state.path);
        let saved_errors = std::mem::take(&mut self.state.errors);
        let saved_defaults = std::mem::take(&mut self.state.defaults);
        let mut checker = Evaluator {
            storage: self.storage,
            local: self.local,
            limits: self.limits,
            mode: (self.mode & (CheckMode::DISABLE_FORMAT | CheckMode::EXCEPTIONS)) | CheckMode::STRICT,
            context: ErrorContext::SCHEMA_VALIDATION,
            state: std::mem::take(&mut self.state),
        };
        let eval_result = checker.eval(&meta, &mut schema);
        let emit_result = if eval_result.is_ok() && !checker.state.errors.is_empty() {
            checker.emit(C::InvalidSchema, "Schema did not pass validation")
        } else {
            Ok(())
        };
        let mut produced = std::mem::take(&mut checker.state.errors);
        checker.state.schema_errors.append(&mut produced);
        checker.state.path = saved_path;
        checker.state.errors = saved_errors;
        checker.state.defaults = saved_defaults;
        self.state = checker.state;
        match eval_result {
            Ok(_) => {}
            Err(SchemaError::ValidationFailed(error)) => {
                return Err(SchemaError::InvalidSchema(error.to_string()));
            }
            Err(error) => return Err(error),
        }
        emit_result?;
        Ok(draft)
    }

    fn evaluate(&mut self, node: &Node, value: &mut Value) -> Result<Annotations, SchemaError> {
        let dialect = self.dialect(node);
        if dialect.is_some()
            && let Some(msg) = node.site_strict_error()
        {
            return Err(SchemaError::InvalidSchema(msg.into()));
        }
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
        if let Some(draft) = dialect {
            strict_dialect(schema, draft)?;
        }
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
                self.step()?;
                if let Some(kind) = option.as_str() {
                    if scalar::matches_type(value, kind, dialect, self.mode)? {
                        return Ok(true);
                    }
                    if convert
                        && let Some(converted) = scalar::coerce(value, kind)?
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
        let result = self.eval(node, candidate.as_mut().unwrap_or(value));
        let matched = self.state.errors.len() == start;
        self.truncate_errors(start);
        match result {
            Err(SchemaError::ValidationFailed(_)) => Ok(None),
            result => result.map(|notes| matched.then_some((notes, candidate))),
        }
    }

    fn candidate(&mut self, value: &Value) -> Result<Option<Value>, SchemaError> {
        if self
            .mode
            .intersects(CheckMode::APPLY_DEFAULTS | CheckMode::COERCE_TYPES)
        {
            self.charge_copy(value, self.state.path.len(), 0)?;
            Ok(Some(value.clone()))
        } else {
            Ok(None)
        }
    }

    fn charge_copy(&mut self, value: &Value, depth: usize, key_bytes: usize) -> Result<(), SchemaError> {
        let mut remaining = self.limits.max_evaluation_steps - self.state.steps;
        let mut bytes = self.limits.max_copied_bytes - self.state.copied_bytes;
        crate::storage::debit(&mut bytes, key_bytes, "max_copied_bytes")?;
        self.limits.check_copy(value, depth, &mut remaining, &mut bytes)?;
        self.state.steps = self.limits.max_evaluation_steps - remaining;
        self.state.copied_bytes = self.limits.max_copied_bytes - bytes;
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
        let modern_any = !exact && self.dialect(node) == Some(Draft::Draft2019_09);
        let start = self.state.errors.len();
        let mut matches = 0;
        let mut mutated = false;
        let mut replacement = None;
        let mut annotations = Annotations::default();
        for index in 0..count {
            let branch_start = self.state.errors.len();
            let mut candidate = self.candidate(value)?;
            let result = self.eval(
                &node.child(&[keyword, &index.to_string()]),
                candidate.as_mut().unwrap_or(value),
            );
            let evaluated = match result {
                Err(SchemaError::ValidationFailed(_)) => continue,
                result => result?,
            };
            if self.state.errors.len() == branch_start {
                matches += 1;
                if matches == 1 {
                    if modern_any && let Some(candidate) = &candidate {
                        mutated = candidate != value;
                    }
                    replacement = candidate;
                }
                annotations.merge(evaluated);
                if !exact && !modern_any {
                    break;
                }
            }
        }
        if matches > 0 && (!exact || matches == 1) {
            self.truncate_errors(start);
            if let Some(replacement) = replacement {
                *value = replacement;
            }
            if modern_any && mutated {
                annotations = Annotations::default();
                let mut committed_matches = 0usize;
                let mode = self.mode;
                self.mode
                    .remove(CheckMode::COERCE_TYPES | CheckMode::APPLY_DEFAULTS);
                let result = (|| {
                    for index in 0..count {
                        if let Some((evaluated, _)) =
                            self.probe(&node.child(&[keyword, &index.to_string()]), value)?
                        {
                            committed_matches += 1;
                            annotations.merge(evaluated);
                        }
                    }
                    Ok::<(), SchemaError>(())
                })();
                self.mode = mode;
                result?;
                if committed_matches == 0 {
                    self.emit(constraint, "Failed to match at least one schema")?;
                    return Ok(());
                }
            }
            notes.merge(annotations);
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

const MAX_MESSAGE_BYTES: usize = 256;

#[derive(Default)]
struct Message(String);

impl fmt::Write for Message {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let remaining = MAX_MESSAGE_BYTES - self.0.len();
        if text.len() <= remaining {
            self.0.push_str(text);
            Ok(())
        } else {
            self.0.push_str(&text[..text.floor_char_boundary(remaining)]);
            // Stop the formatter before it visits the rest of a large JSON value.
            Err(fmt::Error)
        }
    }
}

fn bounded_message(message: impl fmt::Display) -> String {
    let mut buffer = Message::default();
    let _ = write!(buffer, "{message}");
    buffer.0
}

// JSON formatting only observes the prefix of each string, even when it contains no escapes.
struct PreviewValue<'a>(&'a Value);

impl fmt::Display for PreviewValue<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn quoted(out: &mut fmt::Formatter<'_>, text: &str) -> fmt::Result {
            let end = text.floor_char_boundary(text.len().min(MAX_MESSAGE_BYTES));
            let quoted = serde_json::to_string(&text[..end]).map_err(|_| fmt::Error)?;
            out.write_str(&quoted)
        }

        match self.0 {
            Value::String(text) => quoted(out, text),
            Value::Array(items) => {
                out.write_str("[")?;
                for (index, item) in items.iter().enumerate() {
                    if index != 0 {
                        out.write_str(",")?;
                    }
                    write!(out, "{}", PreviewValue(item))?;
                }
                out.write_str("]")
            }
            Value::Object(entries) => {
                out.write_str("{")?;
                for (index, (key, value)) in entries.iter().enumerate() {
                    if index != 0 {
                        out.write_str(",")?;
                    }
                    quoted(out, key)?;
                    write!(out, ":{}", PreviewValue(value))?;
                }
                out.write_str("}")
            }
            scalar => write!(out, "{scalar}"),
        }
    }
}

fn diagnostic_bytes(error: &ValidationError) -> usize {
    error.property.len() + error.pointer.len() + error.message.len()
}

fn type_message(value: &Value, types: &Value, dialect: Option<Draft>) -> String {
    fn describe(buffer: &mut Message, value: &Value, types: &Value, dialect: Option<Draft>) -> fmt::Result {
        let found = match value {
            Value::Null => "Null",
            Value::Bool(_) => "Boolean",
            Value::Number(number) if number.is_i64() => "Integer",
            Value::Number(_) => "Number",
            Value::String(_) => "String",
            Value::Array(_) => "Array",
            Value::Object(_) => "Object",
        };
        write!(buffer, "{found} value found, but ")?;
        let options = types
            .as_array()
            .map_or_else(|| std::slice::from_ref(types), Vec::as_slice);
        if !types.is_array() && !types.is_string() {
            buffer.write_str("different value")?;
        }
        for (index, kind) in options.iter().filter_map(Value::as_str).enumerate() {
            if index != 0 {
                buffer.write_str(" or ")?;
            }
            if dialect.is_none_or(|draft| draft < Draft::Draft7) {
                let article = if kind.starts_with(['a', 'e', 'i', 'o', 'u']) {
                    "an"
                } else {
                    "a"
                };
                write!(buffer, "{article} ")?;
            }
            buffer.write_str(kind)?;
        }
        buffer.write_str(" is required")
    }

    let mut buffer = Message::default();
    let _ = describe(&mut buffer, value, types, dialect);
    buffer.0
}

#[derive(Default)]
struct Defaults {
    properties: HashSet<String>,
    items: HashSet<usize>,
}

impl Evaluator<'_> {
    fn default_for(&mut self, mut node: Node, key_bytes: usize) -> Result<Option<Value>, SchemaError> {
        let mut visited = Vec::new();
        loop {
            self.step()?;
            if self.dialect(&node) == Some(Draft::Draft2019_09)
                && let Some(value) = node.value().get("default")
            {
                self.charge_copy(value, self.state.path.len() + 1, key_bytes)?;
                return Ok(Some(value.clone()));
            }
            let Some(reference) = node.value().get("$ref").and_then(Value::as_str) else {
                return if let Some(value) = node.value().get("default") {
                    self.charge_copy(value, self.state.path.len() + 1, key_bytes)?;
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
            let mut required = HashSet::new();
            if required_only && let Some(names) = schema.get("required").and_then(Value::as_array) {
                for name in names.iter().filter_map(Value::as_str) {
                    self.step()?;
                    required.insert(name);
                }
            }
            for (key, definition) in definitions {
                self.step()?;
                if properties.contains_key(key)
                    || required_only
                        && definition.get("required") != Some(&Value::Bool(true))
                        && !required.contains(key.as_str())
                {
                    continue;
                }
                if let Some(default) = self.default_for(node.child(&["properties", key]), key.len())? {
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
                let Some(default) = self.default_for(child, 0)? else {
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
                self.step()?;
                if value.get(name).is_none() {
                    self.at(name, |this| {
                        this.emit(C::Required, format_args!("The property {name} is required"))
                    })?;
                }
            }
        }
        if matches!(dialect, None | Some(Draft::Draft3))
            && let Some(properties) = schema.get("properties").and_then(Value::as_object)
        {
            for (name, definition) in properties {
                self.step()?;
                if definition.get("required") == Some(&Value::Bool(true)) && value.get(name).is_none() {
                    self.at(name, |this| {
                        this.emit(C::Required, format_args!("The property {name} is required"))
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
                    self.step()?;
                    if value.get(key).is_none() {
                        continue;
                    }
                    if rule.is_object() || rule.is_boolean() {
                        notes.merge(self.eval(&node.child(&[keyword, key]), value)?);
                    } else {
                        let needed = rule
                            .as_array()
                            .map_or_else(|| std::slice::from_ref(rule), Vec::as_slice);
                        for entry in needed {
                            self.step()?;
                            if let Some(name) = entry.as_str()
                                && value.get(name).is_none()
                            {
                                self.emit(
                                    C::Dependencies,
                                    format_args!("The property {key} depends on {name}, which is missing"),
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
                self.step()?;
                if let Some(requirement) = child.get("requires").and_then(Value::as_str)
                    && value.get(key).is_some()
                    && value.get(requirement).is_none()
                {
                    self.emit(
                        C::Requires,
                        format_args!(
                            "The presence of the property {key} requires that {requirement} also be present"
                        ),
                    )?;
                }
            }
        }
        Ok(())
    }

    fn charge_regex(&mut self) -> Result<(), SchemaError> {
        if self.state.regex_compilations >= self.limits.max_regex_compilations {
            return Err(SchemaError::LimitExceeded("max_regex_compilations"));
        }
        self.state.regex_compilations += 1;
        Ok(())
    }

    fn regex(&mut self, pattern: &str) -> Result<Arc<Regex>, SchemaError> {
        if let Some(regex) = self.state.regexes.get(pattern) {
            return Ok(Arc::clone(regex));
        }
        self.charge_regex()?;
        let regex = Arc::new(formats::compile(pattern, self.limits)?);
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
                self.step()?;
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
        if !properties.is_empty()
            && let Some(patterns) = schema.get("patternProperties").and_then(Value::as_object)
        {
            for pattern in patterns.keys() {
                let regex = self.regex(pattern)?;
                let child = node.child(&["patternProperties", pattern]);
                for (key, value) in &mut *properties {
                    self.charge_steps(1 + key.len().div_ceil(256))?;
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
                    self.emit(C::AdditionalProp, format_args!("The property {key} is not defined and the definition does not allow additional properties"))?;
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
                    format_args!("Must contain a {bound} of {} properties", schema[keyword]),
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
                    self.emit(
                        C::PropertyNames,
                        format_args!("Property name {} is invalid", PreviewValue(rule)),
                    )?;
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
                self.step()?;
                let index_string = index.to_string();
                let child = if let Some(tuple) = rules.as_array() {
                    if index < tuple.len() {
                        node.child(&["items", &index_string])
                    } else if let Some(extra) = schema.get("additionalItems") {
                        if extra == &Value::Bool(false) {
                            if !denied {
                                self.emit(C::AdditionalItems, format_args!("The item at index {index} is not defined and the definition does not allow additional items"))?;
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
                format_args!(
                    "There must be a {bound} of {} items in the array, {} found",
                    schema[keyword],
                    items.len()
                ),
            )?;
        }
        if schema.get("uniqueItems") == Some(&Value::Bool(true))
            && !scalar::unique(items, |item| self.charge_value(item))?
        {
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
                        format_args!(
                            "There must be a minimum of {min} valid items in the array, {count} found"
                        ),
                    )?;
                } else {
                    self.emit(C::Contains, "Does not have a value valid to contains schema")?;
                }
            } else if let Some(max) = max.filter(|max| scalar::compare(&count, max).is_gt()) {
                self.emit(
                    C::MaxContains,
                    format_args!("There must be a maximum of {max} valid items in the array, {count} found"),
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
                        self.at(key, |this| this.emit(C::UnevaluatedProperties, format_args!("The property {key} is not evaluated and the definition does not allow unevaluated properties")))?;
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
                        self.at(&key, |this| this.emit(C::UnevaluatedItems, format_args!("The item at index {index} is not evaluated and the definition does not allow unevaluated items")))?;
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
            if schema.get("minLength").is_some() || schema.get("maxLength").is_some() {
                self.charge_steps(text.len().div_ceil(256))?;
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
                        format_args!("Must be at {limit} {} characters long", schema[keyword]),
                    )?;
                }
            }
            if let Some(pattern) = schema.get("pattern").and_then(Value::as_str) {
                self.charge_steps(1 + text.len().div_ceil(256))?;
                if !self.regex(pattern)?.is_match(text) {
                    self.emit(
                        C::Pattern,
                        format_args!("Does not match the regex pattern {pattern}"),
                    )?;
                }
            }
            if matches!(dialect, Some(Draft::Draft7 | Draft::Draft2019_09)) {
                self.content(schema, text)?;
            }
        }
        if let Some(number) = value.as_number() {
            self.number(schema, number, dialect)?;
        } else if dialect.is_none()
            && [
                "minimum",
                "maximum",
                "exclusiveMinimum",
                "exclusiveMaximum",
                "multipleOf",
                "divisibleBy",
            ]
            .iter()
            .any(|keyword| schema.get(keyword).is_some())
            && let Some(text) = value.as_str()
            && let Some(number) = scalar::numeric_string(text)?
        {
            self.number(schema, &number, dialect)?;
        }
        if !self.mode.contains(CheckMode::DISABLE_FORMAT)
            && let Some(format) = schema.get("format").and_then(Value::as_str)
        {
            if format == "regex" && value.is_string() {
                self.charge_regex()?;
            }
            if let Some(error) = formats::check(value, format, dialect, self.limits)? {
                self.emit(error, format_args!("Value is not a valid {format}"))?;
            }
        }
        if let Some(choices) = schema.get("enum").and_then(Value::as_array) {
            let mut matched = false;
            for choice in choices {
                self.step()?;
                if self.equal(choice, value)? {
                    matched = true;
                    break;
                }
            }
            if !matched {
                self.emit(
                    C::Enum,
                    format_args!(
                        "Does not have a value in the enumeration {}",
                        PreviewValue(&schema["enum"])
                    ),
                )?;
            }
        }
        if matches!(
            dialect,
            None | Some(Draft::Draft6 | Draft::Draft7 | Draft::Draft2019_09)
        ) && let Some(expected) = schema.get("const")
            && !self.equal(expected, value)?
        {
            self.emit(
                C::Const,
                format_args!("Does not have a value equal to {}", PreviewValue(expected)),
            )?;
        }
        Ok(())
    }

    fn equal(&mut self, left: &Value, right: &Value) -> Result<bool, SchemaError> {
        if std::mem::discriminant(left) != std::mem::discriminant(right) {
            return Ok(false);
        }
        self.charge_value(left)?;
        self.charge_value(right)?;
        Ok(scalar::equal(left, right))
    }

    fn compare_numbers(&mut self, left: &Number, right: &Number) -> Result<Ordering, SchemaError> {
        self.charge_steps(1 + (left.as_str().len() + right.as_str().len()).div_ceil(64))?;
        Ok(scalar::compare(left, right))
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
                let order = self.compare_numbers(number, limit)?;
                if boolean && (order == Ordering::Equal || order == comparison) {
                    self.emit(
                        exclusive_error,
                        format_args!("Must have a {bound} value {wording} than {limit}"),
                    )?;
                } else if order == comparison {
                    self.emit(
                        inclusive_error,
                        format_args!("Must have a {bound} value {wording} than or equal to {limit}"),
                    )?;
                }
            } else if boolean && dialect.is_none() {
                self.emit(missing_error, format_args!("The {bound} keyword is missing"))?;
            }
            if numeric && let Some(limit) = exclusion.and_then(Value::as_number) {
                let order = self.compare_numbers(number, limit)?;
                if order == comparison || order == Ordering::Equal {
                    self.emit(
                        exclusive_error,
                        format_args!("Must have a {bound} value {wording} than {limit}"),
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
                && !scalar::multiple_of(number, divisor, |steps| self.charge_steps(steps))?
            {
                if constraint == C::DivisibleBy {
                    self.emit(constraint, format_args!("Is not divisible by {divisor}"))?;
                } else {
                    self.emit(constraint, format_args!("Must be a multiple of {divisor}"))?;
                }
            }
        }
        Ok(())
    }

    fn content(&mut self, schema: &Value, value: &str) -> Result<(), SchemaError> {
        let encoding = schema.get("contentEncoding").and_then(Value::as_str);
        let media_type = schema.get("contentMediaType");
        if encoding != Some("base64") && media_type.is_none() {
            return Ok(());
        }
        self.charge_steps(value.len().div_ceil(256))?;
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
            _ => value.as_bytes(),
        };
        if let Some(media_type) = media_type {
            let parsed = match (media_type.as_str(), std::str::from_utf8(bytes)) {
                (Some("application/json"), Ok(text)) => {
                    crate::json::validate_json_syntax_bounded(text, self.limits.max_depth, |steps| {
                        self.charge_steps(steps)
                    })
                }
                _ => Err(SchemaError::InvalidArgument(
                    "unsupported or invalid media type".into(),
                )),
            };
            match parsed {
                Ok(_) => {}
                Err(error @ SchemaError::LimitExceeded(_)) => return Err(error),
                Err(_) => self.emit(C::ContentMediaType, "Value is not valid with content media type")?,
            }
        }
        Ok(())
    }
}
