//! Coerce a document with PHP-style validation and check a Laravel input field.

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
