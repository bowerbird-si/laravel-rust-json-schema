//! Compiles and executes the code snippets shown in docs/ and docs/home.toml.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use laravel::{Application, validation::Rules};
use laravel_rust_json_schema::{
    CheckMode, ConfigError, ConstraintError, Draft, ErrorContext, JsonSchema, JsonSchemaConfig,
    JsonSchemaServiceProvider, SchemaError, SecurityLimits, Validator,
};
use serde_json::json;

#[test]
fn home_coerce_and_inspect_errors_examples() -> Result<(), SchemaError> {
    let schema = json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "type": "object",
        "required": ["quantity"],
        "properties": {"quantity": {"type": "integer", "minimum": 1}}
    });
    let mut payload = json!({"quantity": "3"});
    let mut validator = Validator::new().with_check_mode(CheckMode::STRICT);
    assert!(!validator.check(&payload, &schema)?.is_empty());
    validator.validate(
        &mut payload,
        Some(&schema),
        Some(CheckMode::STRICT | CheckMode::COERCE_TYPES),
    )?;
    assert!(validator.is_valid());
    assert_eq!(payload, json!({"quantity": 3}));

    let nested_schema = json!({
        "type": "object",
        "properties": {
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {"price": {"type": "number"}}
                }
            }
        }
    });
    let mut nested_validator = Validator::new();
    nested_validator.check(&json!({"items": [{"price": "free"}]}), &nested_schema)?;
    let error = &nested_validator.errors()[0];
    assert_eq!(error.property, "items[0].price");
    assert_eq!(error.pointer, "/items/0/price");
    assert_eq!(error.constraint, ConstraintError::Type);
    Ok(())
}

#[tokio::test]
async fn cookbook_shared_ref_registry_and_json_string() -> laravel::Result<()> {
    const MONEY: &str = "https://example.test/schemas/money.json";
    const INVOICE: &str = "https://example.test/schemas/invoice.json";

    let money = json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "type": "object",
        "required": ["amount", "currency"],
        "properties": {
            "amount": {"type": "integer", "minimum": 0},
            "currency": {"type": "string", "pattern": "^[A-Z]{3}$"}
        }
    });
    let invoice = json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "$id": INVOICE,
        "type": "object",
        "required": ["total"],
        "properties": {
            "total": {"$ref": "money.json"}
        }
    });

    let app = Application::configure()
        .with_env("APP_ENV", "testing")
        .with_providers(|providers| {
            providers.add(
                JsonSchemaServiceProvider::new()
                    .with_schema(MONEY, money)
                    .with_schema(INVOICE, invoice),
            );
        })
        .create();
    app.boot().await?;

    app.scope(async || {
        let rules = Rules::new().field("invoice", [JsonSchema::from_ref(INVOICE).strict(true)]);
        let input = [(
            "invoice".to_owned(),
            json!({"total": {"amount": 2500, "currency": "EUR"}}),
        )]
        .into_iter()
        .collect();
        rules.validate(&input).await
    })
    .await?;

    let metadata_schema = json!({
        "type": "object",
        "required": ["source"],
        "properties": {"source": {"type": "string", "minLength": 1}}
    });
    app.scope(async || {
        let rules = Rules::new().field(
            "metadata",
            [JsonSchema::new(metadata_schema).parse_json_string(true)],
        );
        let input = [("metadata".to_owned(), json!("{\"source\":\"web\"}"))]
            .into_iter()
            .collect();
        rules.validate(&input).await
    })
    .await?;

    Ok(())
}

#[test]
fn cookbook_query_defaults_and_meta_schema_and_config() -> Result<(), SchemaError> {
    let schema = json!({
        "type": "object",
        "properties": {
            "page": {"type": "integer", "minimum": 1, "default": 1},
            "per_page": {"type": "integer", "minimum": 1, "maximum": 100, "default": 25},
            "include_archived": {"type": "boolean", "default": false}
        }
    });
    let mut query = json!({"page": "2", "include_archived": "true"});
    let mut validator = Validator::new();
    let mask = validator.validate(
        &mut query,
        Some(&schema),
        Some(CheckMode::COERCE_TYPES | CheckMode::APPLY_DEFAULTS),
    )?;
    assert!(mask.is_empty());
    assert_eq!(
        query,
        json!({"page": 2, "per_page": 25, "include_archived": true})
    );

    let invalid_schema = json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "type": "string",
        "maxLength": "not-an-integer"
    });
    let mut data = json!("hello");
    let mut strict_validator = Validator::new().with_default_dialect(Draft::Draft7);
    let schema_mask = strict_validator.validate(
        &mut data,
        Some(&invalid_schema),
        Some(CheckMode::STRICT | CheckMode::VALIDATE_SCHEMA),
    )?;
    assert!(schema_mask.contains(ErrorContext::SCHEMA_VALIDATION));
    assert!(
        !strict_validator
            .errors_for_context(ErrorContext::SCHEMA_VALIDATION)
            .is_empty()
    );

    let mut config = JsonSchemaConfig::default();
    config.max_depth = 0;
    assert!(matches!(
        config.validate(),
        Err(ConfigError::ZeroLimit("JSON_SCHEMA_MAX_DEPTH"))
    ));
    let _rule = JsonSchema::new(json!({"type": "object"}))
        .strict(true)
        .dialect(Draft::Draft7)
        .disable_format(false)
        .validate_schema(true)
        .limits(SecurityLimits::default().with_max_depth(16))
        .with_message("Provide a valid :attribute payload.");
    Ok(())
}
