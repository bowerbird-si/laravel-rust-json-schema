use std::sync::Arc;

use laravel::{
    config::{Config, Env},
    container::{Container, Registrar},
    foundation::ServiceProvider,
};
use serde_json::Value;

use crate::{JsonSchemaConfig, JsonSchemaService};

/// Registers a Laravel singleton for PHP's `JsonSchema\Validator` and `SchemaStorage`.
///
/// ```
/// use laravel::Application;
/// use laravel_rust_json_schema::JsonSchemaServiceProvider;
/// let _builder = Application::configure().with_providers(|providers| {
///     providers.add(JsonSchemaServiceProvider::new());
/// });
/// ```
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct JsonSchemaServiceProvider {
    schemas: Arc<Vec<(String, Value)>>,
}

impl JsonSchemaServiceProvider {
    /// Create the provider for PHP's `JsonSchema\Validator`.
    ///
    /// ```
    /// use laravel_rust_json_schema::JsonSchemaServiceProvider;
    /// let provider = JsonSchemaServiceProvider::new();
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue a schema for PHP-style `SchemaStorage::addSchema` registration at application boot.
    ///
    /// ```
    /// use laravel_rust_json_schema::JsonSchemaServiceProvider;
    /// use serde_json::json;
    /// let provider = JsonSchemaServiceProvider::new()
    ///     .with_schema("https://example.test/product", json!({"type": "object"}));
    /// ```
    #[must_use]
    pub fn with_schema(mut self, uri: impl Into<String>, schema: Value) -> Self {
        Arc::make_mut(&mut self.schemas).push((uri.into(), schema));
        self
    }
}

impl ServiceProvider for JsonSchemaServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        let schemas = Arc::clone(&self.schemas);
        app.singleton(move |app: Container| {
            let schemas = Arc::clone(&schemas);
            async move {
                let mut service = JsonSchemaService::new(app.config().section::<JsonSchemaConfig>().clone());
                for (uri, schema) in schemas.iter() {
                    service.register_schema(uri, schema).map_err(|_| {
                        laravel::abort_with(500, "A configured JSON schema could not be registered.")
                    })?;
                }
                Ok(service)
            }
        });
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        app.config()
            .section::<JsonSchemaConfig>()
            .validate()
            .map_err(|error| laravel::abort_with(500, error.to_string()))?;
        app.resolve::<JsonSchemaService>().await?;
        Ok(())
    }
}
