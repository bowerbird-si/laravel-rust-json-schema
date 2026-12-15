use std::sync::Arc;

use serde_json::Value;

use crate::{CheckMode, JsonSchemaConfig, SchemaError, SchemaStorage, ValidationError, Validator};

/// Application singleton for PHP's `JsonSchema\Validator` and offline `SchemaStorage`.
///
/// ```
/// use laravel_rust_json_schema::{JsonSchemaConfig, JsonSchemaService};
/// use serde_json::json;
/// let service = JsonSchemaService::new(JsonSchemaConfig::default());
/// assert!(service.check(&json!(5), &json!({"type": "integer"}))?.is_empty());
/// # Ok::<(), laravel_rust_json_schema::SchemaError>(())
/// ```
#[derive(Clone)]
pub struct JsonSchemaService {
    config: Arc<JsonSchemaConfig>,
    storage: Arc<SchemaStorage>,
}

impl JsonSchemaService {
    /// Create a service with PHP-style validation settings and an empty offline registry.
    ///
    /// ```
    /// use laravel_rust_json_schema::{JsonSchemaConfig, JsonSchemaService};
    /// let service = JsonSchemaService::new(JsonSchemaConfig::default());
    /// ```
    pub fn new(config: JsonSchemaConfig) -> Self {
        let storage = SchemaStorage::new().with_limits(config.security_limits());
        Self {
            config: Arc::new(config),
            storage: Arc::new(storage),
        }
    }

    /// Register a schema URI, like PHP's `SchemaStorage::addSchema`.
    ///
    /// ```
    /// # use laravel_rust_json_schema::{JsonSchemaConfig, JsonSchemaService};
    /// # use serde_json::json;
    /// let service = JsonSchemaService::new(JsonSchemaConfig::default())
    ///     .with_schema("https://example.test/quantity", json!({"minimum": 1}))?;
    /// # Ok::<(), laravel_rust_json_schema::SchemaError>(())
    /// ```
    pub fn with_schema(mut self, uri: impl AsRef<str>, schema: Value) -> Result<Self, SchemaError> {
        self.register_schema(uri.as_ref(), &schema)?;
        Ok(self)
    }

    pub(crate) fn register_schema(&mut self, uri: &str, schema: &Value) -> Result<(), SchemaError> {
        Arc::make_mut(&mut self.storage).add_schema(uri, schema)
    }

    /// Return the settings used for PHP's `Factory` and its Laravel rule.
    ///
    /// ```
    /// # use laravel_rust_json_schema::{JsonSchemaConfig, JsonSchemaService};
    /// let service = JsonSchemaService::new(JsonSchemaConfig::default());
    /// assert!(!service.config().strict);
    /// ```
    pub fn config(&self) -> &JsonSchemaConfig {
        &self.config
    }

    /// Create a fresh PHP-style `Validator` with this service's settings and registered schemas.
    ///
    /// ```
    /// # use laravel_rust_json_schema::{JsonSchemaConfig, JsonSchemaService};
    /// let validator = JsonSchemaService::new(JsonSchemaConfig::default()).validator();
    /// assert!(validator.errors().is_empty());
    /// ```
    pub fn validator(&self) -> Validator {
        Validator::new()
            .with_storage((*self.storage).clone())
            .with_default_dialect(self.config.default_dialect)
            .with_check_mode(self.config.check_mode())
            .with_limits(self.config.security_limits())
    }

    /// Validate a document like PHP's `Validator::validate` and return its assertion errors.
    ///
    /// ```
    /// # use laravel_rust_json_schema::{JsonSchemaConfig, JsonSchemaService};
    /// # use serde_json::json;
    /// let service = JsonSchemaService::new(JsonSchemaConfig::default());
    /// assert!(!service.validate(&mut json!(0), &json!({"minimum": 1}))?.is_empty());
    /// # Ok::<(), laravel_rust_json_schema::SchemaError>(())
    /// ```
    pub fn validate(&self, value: &mut Value, schema: &Value) -> Result<Vec<ValidationError>, SchemaError> {
        let mut validator = self.validator();
        validator.validate(value, Some(schema), None)?;
        Ok(validator.errors().to_vec())
    }

    /// Check a copy of the input, like PHP's `Validator::check`.
    ///
    /// ```
    /// # use laravel_rust_json_schema::{JsonSchemaConfig, JsonSchemaService};
    /// # use serde_json::json;
    /// let service = JsonSchemaService::new(JsonSchemaConfig::default());
    /// assert!(service.check(&json!("ready"), &json!({"type": "string"}))?.is_empty());
    /// # Ok::<(), laravel_rust_json_schema::SchemaError>(())
    /// ```
    pub fn check(&self, value: &Value, schema: &Value) -> Result<Vec<ValidationError>, SchemaError> {
        let mut validator = self.validator();
        validator.check(value, schema)?;
        Ok(validator.errors().to_vec())
    }

    /// Coerce types in place as in PHP's `Validator::coerce`, honoring application check flags.
    ///
    /// ```
    /// # use laravel_rust_json_schema::{JsonSchemaConfig, JsonSchemaService};
    /// # use serde_json::json;
    /// let service = JsonSchemaService::new(JsonSchemaConfig::default());
    /// let mut value = json!("2");
    /// assert!(service.coerce(&mut value, &json!({"type": "integer"}))?.is_empty());
    /// assert_eq!(value, json!(2));
    /// # Ok::<(), laravel_rust_json_schema::SchemaError>(())
    /// ```
    pub fn coerce(&self, value: &mut Value, schema: &Value) -> Result<Vec<ValidationError>, SchemaError> {
        let mut validator = self.validator();
        let mode = self.config.check_mode() | CheckMode::COERCE_TYPES;
        validator.validate(value, Some(schema), Some(mode))?;
        Ok(validator.errors().to_vec())
    }

    /// Check a document against a URI registered as in PHP's `SchemaStorage::addSchema`.
    ///
    /// ```
    /// # use laravel_rust_json_schema::{JsonSchemaConfig, JsonSchemaService};
    /// # use serde_json::json;
    /// let uri = "https://example.test/quantity";
    /// let service = JsonSchemaService::new(JsonSchemaConfig::default())
    ///     .with_schema(uri, json!({"type": "integer"}))?;
    /// assert!(service.validate_ref(&json!(1), uri)?.is_empty());
    /// # Ok::<(), laravel_rust_json_schema::SchemaError>(())
    /// ```
    pub fn validate_ref(&self, value: &Value, schema_uri: &str) -> Result<Vec<ValidationError>, SchemaError> {
        let mut validator = self.validator();
        validator.check_ref(value, schema_uri)?;
        Ok(validator.errors().to_vec())
    }
}
