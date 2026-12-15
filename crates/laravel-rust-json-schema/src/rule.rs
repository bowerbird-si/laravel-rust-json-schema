use std::{fmt, future::Future, panic::Location, sync::Arc};

use laravel::{
    context::Context,
    validation::{Field, InputValue, Rule, RuleError, ValidationRule},
};
use serde_json::Value;

use crate::{
    CheckMode, Draft, JsonSchemaConfig, JsonSchemaService, SchemaError, SecurityLimits, config::set_flag,
};

#[derive(Clone)]
enum Schema {
    Inline(Arc<Value>),
    Registered(String),
}

/// Laravel rule backed by PHP's `JsonSchema\Validator::check`.
///
/// Use Laravel's `required` rule for missing input. The rule checks a local JSON
/// value, so coercion and defaults do not change the submitted Laravel input.
///
/// ```
/// use laravel_rust_json_schema::JsonSchema;
/// use serde_json::json;
/// #[laravel::input]
/// #[validate(anyone)]
/// struct StoreProduct {
///     #[validate(required, JsonSchema::new(json!({"type": "object"})))]
///     product: serde_json::Value,
/// }
/// ```
#[derive(Clone)]
pub struct JsonSchema {
    schema: Schema,
    dialect: Option<Draft>,
    mode: Option<CheckMode>,
    strict: Option<bool>,
    disable_format: Option<bool>,
    validate_schema: Option<bool>,
    parse_json_string: bool,
    limits: Option<SecurityLimits>,
    message: Option<String>,
}

impl fmt::Debug for JsonSchema {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonSchema").finish_non_exhaustive()
    }
}

impl JsonSchema {
    /// Supply an inline schema as in PHP's `Validator::check`.
    ///
    /// ```
    /// # use laravel_rust_json_schema::JsonSchema;
    /// let rule = JsonSchema::new(serde_json::json!({"type": "object"}));
    /// ```
    pub fn new(schema: Value) -> Self {
        Self::with_source(Schema::Inline(Arc::new(schema)))
    }

    /// Select a schema added to the application registry via PHP-style `SchemaStorage::addSchema`.
    ///
    /// ```
    /// # use laravel_rust_json_schema::JsonSchema;
    /// let rule = JsonSchema::from_ref("https://example.test/product");
    /// ```
    pub fn from_ref(uri: impl Into<String>) -> Self {
        Self::with_source(Schema::Registered(uri.into()))
    }

    fn with_source(schema: Schema) -> Self {
        Self {
            schema,
            dialect: None,
            mode: None,
            strict: None,
            disable_format: None,
            validate_schema: None,
            parse_json_string: false,
            limits: None,
            message: None,
        }
    }

    /// Override PHP's `CHECK_MODE_STRICT` flag.
    ///
    /// ```
    /// # use laravel_rust_json_schema::JsonSchema;
    /// let rule = JsonSchema::new(serde_json::json!({})).strict(true);
    /// ```
    #[must_use]
    pub fn strict(mut self, enabled: bool) -> Self {
        self.strict = Some(enabled);
        self
    }

    /// Override PHP's `Factory::setDefaultDialect` fallback in strict mode.
    ///
    /// ```
    /// # use laravel_rust_json_schema::{Draft, JsonSchema};
    /// let rule = JsonSchema::new(serde_json::json!({})).strict(true).dialect(Draft::Draft7);
    /// ```
    #[must_use]
    pub fn dialect(mut self, dialect: Draft) -> Self {
        self.dialect = Some(dialect);
        self
    }

    /// Replace the application `CHECK_MODE_*` flags before applying individual rule overrides.
    ///
    /// ```
    /// # use laravel_rust_json_schema::{CheckMode, JsonSchema};
    /// let rule = JsonSchema::new(serde_json::json!({})).check_mode(CheckMode::STRICT);
    /// ```
    #[must_use]
    pub fn check_mode(mut self, mode: CheckMode) -> Self {
        self.mode = Some(mode);
        self
    }

    /// Override PHP's `CHECK_MODE_DISABLE_FORMAT` flag.
    ///
    /// ```
    /// # use laravel_rust_json_schema::JsonSchema;
    /// let rule = JsonSchema::new(serde_json::json!({"format": "email"})).disable_format(true);
    /// ```
    #[must_use]
    pub fn disable_format(mut self, enabled: bool) -> Self {
        self.disable_format = Some(enabled);
        self
    }

    /// Override PHP's `CHECK_MODE_VALIDATE_SCHEMA` flag.
    ///
    /// ```
    /// # use laravel_rust_json_schema::JsonSchema;
    /// let rule = JsonSchema::new(serde_json::json!({})).validate_schema(true);
    /// ```
    #[must_use]
    pub fn validate_schema(mut self, enabled: bool) -> Self {
        self.validate_schema = Some(enabled);
        self
    }

    /// Decode top-level string fields as with PHP's `json_decode` before validation.
    ///
    /// This is off by default. Decoding applies the application's byte limit and
    /// the JSON parser's nesting guard. Validation applies the effective schema depth limit.
    ///
    /// ```
    /// # use laravel_rust_json_schema::JsonSchema;
    /// let rule = JsonSchema::new(serde_json::json!({"type": "object"})).parse_json_string(true);
    /// ```
    #[must_use]
    pub fn parse_json_string(mut self, enabled: bool) -> Self {
        self.parse_json_string = enabled;
        self
    }

    /// Override the per-check resource limits for PHP's validator.
    ///
    /// ```
    /// # use laravel_rust_json_schema::{JsonSchema, SecurityLimits};
    /// let rule = JsonSchema::new(serde_json::json!({}))
    ///     .limits(SecurityLimits::default().with_max_depth(10));
    /// ```
    #[must_use]
    pub fn limits(mut self, limits: SecurityLimits) -> Self {
        self.limits = Some(limits);
        self
    }

    /// Set the message template used by Laravel's validation failure.
    ///
    /// ```
    /// # use laravel_rust_json_schema::JsonSchema;
    /// let rule = JsonSchema::new(serde_json::json!({})).with_message("Check :attribute.");
    /// ```
    #[must_use]
    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Apply Laravel's rule message override and convert to a framework [`Rule`].
    ///
    /// ```
    /// # use laravel_rust_json_schema::JsonSchema;
    /// let rule = JsonSchema::new(serde_json::json!({})).message("Check :attribute.");
    /// ```
    #[must_use]
    pub fn message(self, message: impl Into<String>) -> Rule {
        Rule::custom(self).message(message)
    }

    fn evaluate(&self, input: &InputValue, service: &JsonSchemaService) -> Result<bool, &'static str> {
        let config = service.config();
        let limits = self.limits.unwrap_or_else(|| config.security_limits());
        let value = if self.parse_json_string
            && let Some(raw) = input.as_str()
        {
            if raw.len() > config.max_json_string_bytes {
                return Err("json_string_limit");
            }
            laravel_rust_json_schema_core::parse_json_bounded(raw, limits.max_depth)
                .map_err(schema_category)?
        } else {
            input_to_json(input, limits.max_depth)?
        };

        let mut mode = self.mode.unwrap_or_else(|| config.check_mode());
        set_flag(&mut mode, CheckMode::STRICT, self.strict);
        set_flag(&mut mode, CheckMode::DISABLE_FORMAT, self.disable_format);
        set_flag(&mut mode, CheckMode::VALIDATE_SCHEMA, self.validate_schema);
        let mut validator = service
            .validator()
            .with_limits(limits)
            .with_check_mode(mode | CheckMode::EXCEPTIONS)
            .with_default_dialect(self.dialect.unwrap_or(config.default_dialect));
        let result = match &self.schema {
            Schema::Inline(schema) => validator.check(&value, schema),
            Schema::Registered(uri) => validator.check_ref(&value, uri),
        };
        match result {
            Err(SchemaError::ValidationFailed(_)) => Ok(false),
            result => result.map(|errors| errors.is_empty()).map_err(schema_category),
        }
    }
}

fn input_to_json(input: &InputValue, remaining_depth: usize) -> Result<Value, &'static str> {
    let child = |input| {
        let depth = remaining_depth.checked_sub(1).ok_or("limit_exceeded")?;
        input_to_json(input, depth)
    };
    if input.is_null() {
        Ok(Value::Null)
    } else if let Some(value) = input.as_bool() {
        Ok(Value::Bool(value))
    } else if let Some(number) = input.as_number() {
        serde_json::from_str(number.as_str())
            .map(Value::Number)
            .map_err(|_| "invalid_number")
    } else if let Some(value) = input.as_str() {
        Ok(Value::String(value.to_owned()))
    } else if let Some(items) = input.as_array() {
        items
            .iter()
            .map(child)
            .collect::<Result<_, _>>()
            .map(Value::Array)
    } else if let Some(entries) = input.as_object() {
        entries
            .iter()
            .map(|(key, value)| child(value).map(|value| (key.clone(), value)))
            .collect::<Result<_, _>>()
            .map(Value::Object)
    } else {
        Err("uploaded_file")
    }
}

fn schema_category(error: SchemaError) -> &'static str {
    match error {
        SchemaError::InvalidArgument(_) => "invalid_argument",
        SchemaError::InvalidSchema(_) => "invalid_schema",
        SchemaError::UnresolvablePointer(_) => "unresolvable_pointer",
        SchemaError::CyclicReference(_) => "cyclic_reference",
        SchemaError::ResourceNotFound(_) => "resource_not_found",
        SchemaError::RemoteRetrievalDisabled(_) => "remote_retrieval_disabled",
        SchemaError::UriResolution(_) => "uri_resolution",
        SchemaError::InvalidRegex(_) => "invalid_regex",
        SchemaError::LimitExceeded(_) => "limit_exceeded",
        SchemaError::ValidationFailed(_) => "validation_failed",
        _ => "schema_error",
    }
}

#[track_caller]
fn resolve_service() -> impl Future<Output = Result<Option<JsonSchemaService>, &'static str>> {
    let caller = Location::caller();
    let resolution = laravel::resolve::<JsonSchemaService>();
    async move {
        match resolution.await {
            Ok(service) => Ok(Some((*service).clone())),
            // Laravel 0.3 attributes a missing binding to the resolve call site.
            // A factory error retains the location where that error originated.
            Err(error) if error.location() == Some(caller) => Ok(None),
            Err(_) => Err("service_unavailable"),
        }
    }
}

impl ValidationRule for JsonSchema {
    fn implicit(&self) -> bool {
        true
    }

    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let Some(input) = field.value else {
            return Ok(());
        };

        let service = if Context::current().is_some() {
            resolve_service().await
        } else {
            Ok(None)
        };
        let fallback;
        let (message, outcome) = match &service {
            Ok(service) => {
                let service = if let Some(service) = service {
                    service
                } else {
                    fallback = JsonSchemaService::new(JsonSchemaConfig::default());
                    &fallback
                };
                (service.config().message.as_str(), self.evaluate(input, service))
            }
            Err(category) => (crate::DEFAULT_VALIDATION_MESSAGE, Err(*category)),
        };
        if let Err(category) = outcome {
            tracing::warn!(category, "JSON schema validation failed");
        }
        if outcome == Ok(true) {
            Ok(())
        } else {
            Err(field.reject(self.message.as_deref().unwrap_or(message)))
        }
    }
}

impl From<JsonSchema> for Rule {
    fn from(rule: JsonSchema) -> Self {
        Self::custom(rule)
    }
}
