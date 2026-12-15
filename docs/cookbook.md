# Cookbook

End-to-end recipes for validating API payloads, sharing schemas across `$ref` registries, coercing form values, applying schema defaults, and decoding JSON strings.

## Pre-register shared schemas for cross-document `$ref`

**Goal:** share reusable subschemas (such as address or money definitions) across multiple endpoints without enabling remote network fetching.

**Setup:** register each schema URI on `JsonSchemaServiceProvider` at startup and reference the root schema URI in `JsonSchema::from_ref`.

```rust
use laravel::{Application, validation::Rules};
use laravel_rust_json_schema::{JsonSchema, JsonSchemaServiceProvider};
use serde_json::json;

const MONEY: &str = "https://example.test/schemas/money.json";
const INVOICE: &str = "https://example.test/schemas/invoice.json";

async fn validate_invoice(payload: serde_json::Value) -> laravel::Result<()> {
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
        let input = [("invoice".to_owned(), payload)].into_iter().collect();
        rules.validate(&input).await
    })
    .await
}
```

**How it works and pitfalls:** `JsonSchemaService::validate_ref` resolves relative references against the registered URI (`INVOICE`), so `"$ref": "money.json"` resolves to `https://example.test/schemas/money.json` from the offline registry. If any referenced URI was not registered, validation fails closed with `SchemaError::RemoteRetrievalDisabled` and the rule rejects the input.

## Coerce query parameters and fill schema defaults

**Goal:** normalize stringified query or form inputs into typed JSON values while inserting defaults for omitted fields.

**Setup:** use `Validator::validate` with `CheckMode::COERCE_TYPES | CheckMode::APPLY_DEFAULTS`.

```rust
use laravel_rust_json_schema::{CheckMode, SchemaError, Validator};
use serde_json::json;

fn normalize_query() -> Result<(), SchemaError> {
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
    Ok(())
}
```

**How it works and pitfalls:** `Validator::validate` mutates `query` in place. When using `JsonSchema` as a Laravel validation rule, the rule checks a local copy of the `InputValue`, so coercion and defaults do not rewrite the request body; call `JsonSchemaService::validate` or `JsonSchemaService::coerce` in your handler when you need the coerced value.

## Validate stringified JSON form fields

**Goal:** validate a form field whose value arrives as a raw JSON string (for example a webhook payload or multipart metadata field).

**Setup:** call `.parse_json_string(true)` on the `JsonSchema` rule.

```rust
use laravel::{Application, validation::Rules};
use laravel_rust_json_schema::{JsonSchema, JsonSchemaServiceProvider};
use serde_json::json;

async fn validate_metadata_field(raw_json: &str) -> laravel::Result<()> {
    let app = Application::configure()
        .with_env("APP_ENV", "testing")
        .with_providers(|providers| {
            providers.add(JsonSchemaServiceProvider::new());
        })
        .create();
    app.boot().await?;

    let schema = json!({
        "type": "object",
        "required": ["source"],
        "properties": {"source": {"type": "string", "minLength": 1}}
    });

    app.scope(async || {
        let rules = Rules::new().field(
            "metadata",
            [JsonSchema::new(schema).parse_json_string(true)],
        );
        let input = [("metadata".to_owned(), json!(raw_json))]
            .into_iter()
            .collect();
        rules.validate(&input).await
    })
    .await
}
```

**How it works and pitfalls:** `parse_json_string(true)` checks `JSON_SCHEMA_MAX_JSON_STRING_BYTES` (default 1 MiB) before calling `serde_json::from_str`. Malformed JSON, oversized strings, and uploaded files (`InputValue::File`) all fail validation closed with the configured message.

## Validate schemas against their meta-schema and inspect error contexts

**Goal:** reject invalid user-supplied schemas and distinguish schema errors from document errors.

**Setup:** pass `CheckMode::STRICT | CheckMode::VALIDATE_SCHEMA` to `Validator::validate`.

```rust
use laravel_rust_json_schema::{CheckMode, Draft, ErrorContext, SchemaError, Validator};
use serde_json::json;

fn check_schema_and_document() -> Result<(), SchemaError> {
    let invalid_schema = json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "type": "string",
        "maxLength": "not-an-integer"
    });
    let mut data = json!("hello");
    let mut validator = Validator::new().with_default_dialect(Draft::Draft7);

    let mask = validator.validate(
        &mut data,
        Some(&invalid_schema),
        Some(CheckMode::STRICT | CheckMode::VALIDATE_SCHEMA),
    )?;

    assert!(mask.contains(ErrorContext::SCHEMA_VALIDATION));
    assert!(!validator.errors_for_context(ErrorContext::SCHEMA_VALIDATION).is_empty());
    Ok(())
}
```

**How it works and pitfalls:** `CheckMode::VALIDATE_SCHEMA` loads the Draft 3, 4, 6, 7, or 2019-09 meta-schema embedded inside `laravel-rust-json-schema-core`, so it never makes network requests even when `$schema` is an `http://` or `https://` URI.
