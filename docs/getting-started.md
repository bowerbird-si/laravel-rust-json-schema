# Getting started

Install `laravel-rust-json-schema`, validate a JSON payload with type coercion, and wire the `JsonSchema` rule into a Laravel for Rust application.

## Prerequisites

- Rust 1.99 or newer (edition 2024).
- Laravel for Rust 0.3 when using the adapter crate (`laravel-rust-json-schema`). Use `laravel-rust-json-schema-core` directly if you do not use Laravel for Rust.

## Installation

Add the Laravel adapter crate and the direct dependencies used by the quick start below:

```shellscript
cargo add --git https://github.com/bowerbird-si/laravel-rust-json-schema laravel-rust-json-schema
cargo add laravel-rust@0.3 --no-default-features
cargo add serde_json@1.0.157
cargo add tokio@1 --features macros,rt-multi-thread
```

If you only need the framework-free validator, add the core crate and `serde_json` instead:

```shellscript
cargo add --git https://github.com/bowerbird-si/laravel-rust-json-schema laravel-rust-json-schema-core
cargo add serde_json@1.0.157
```

## Validate a payload and register the Laravel provider

The program below mirrors [`crates/laravel-rust-json-schema/examples/quickstart.rs`](../crates/laravel-rust-json-schema/examples/quickstart.rs). It validates and coerces a document directly with `Validator`, then registers the same schema on `JsonSchemaServiceProvider` and enforces it with `JsonSchema::from_ref`.

```rust
use laravel::{Application, validation::Rules};
use laravel_rust_json_schema::{CheckMode, JsonSchema, JsonSchemaServiceProvider, Validator};
use serde_json::json;

const ORDER: &str = "https://example.test/schemas/order";

#[tokio::main]
async fn main() -> laravel::Result<()> {
    let schema = json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "type": "object",
        "required": ["quantity"],
        "properties": {"quantity": {"type": "integer", "minimum": 1}}
    });
    let mut payload = json!({"quantity": "3"});
    let mut validator = Validator::new().with_check_mode(CheckMode::STRICT);
    assert!(!validator.check(&payload, &schema)?.is_empty());
    assert!(
        validator
            .validate(
                &mut payload,
                Some(&schema),
                Some(CheckMode::STRICT | CheckMode::COERCE_TYPES)
            )?
            .is_empty()
    );
    assert_eq!(payload, json!({"quantity": 3}));

    let app = Application::configure()
        .with_env("APP_ENV", "testing")
        .with_providers(|providers| {
            providers.add(JsonSchemaServiceProvider::new().with_schema(ORDER, schema));
        })
        .create();
    app.boot().await?;
    app.scope(async || {
        let rules = Rules::new().field("order", [JsonSchema::from_ref(ORDER).strict(true)]);
        let input = [("order".to_owned(), payload)].into_iter().collect();
        rules.validate(&input).await
    })
    .await?;
    Ok(())
}
```

## Using the `JsonSchema` rule on an input struct

Attach `JsonSchema::new(...)` or `JsonSchema::from_ref(...)` alongside Laravel's `required` rule:

```rust
use laravel_rust_json_schema::JsonSchema;
use serde_json::json;

#[laravel::input]
#[validate(anyone)]
struct StoreProduct {
    #[validate(required, JsonSchema::new(json!({"type": "object"})))]
    product: serde_json::Value,
}
```

## Next

- Read [Configuration](configuration.md) to tune dialects, check modes, and `SecurityLimits`.
- Read [Cookbook](cookbook.md) for recipes covering `$ref` registries, defaults, coercion, and JSON strings.
- Read [Security](security.md) before accepting untrusted schemas or request payloads.
