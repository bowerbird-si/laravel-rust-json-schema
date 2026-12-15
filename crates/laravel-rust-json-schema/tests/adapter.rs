//! Laravel configuration, schema registration, and request validation.

use laravel::{
    Application,
    http::{UploadedFile, client::Attachment},
    testing::MakesHttpRequests,
    validation::{Rule, Rules, Valid},
};
use laravel_rust_json_schema::{
    CheckMode, ConfigError, DEFAULT_VALIDATION_MESSAGE, Draft, JsonSchema, JsonSchemaConfig,
    JsonSchemaService, JsonSchemaServiceProvider, SchemaError, SecurityLimits,
};
use serde_json::{Value, json};

const QUANTITY: &str = "https://example.test/schemas/quantity";
const ORDER: &str = "https://example.test/schemas/order";
const META: &str = "http://json-schema.org/draft-07/schema#";

fn order_schema() -> Value {
    json!({
        "type": "object",
        "required": ["quantity"],
        "properties": {"quantity": {"type": "integer", "minimum": 1}}
    })
}

fn provider() -> JsonSchemaServiceProvider {
    JsonSchemaServiceProvider::new()
        .with_schema(ORDER, json!({"$ref": "quantity"}))
        .with_schema(QUANTITY, order_schema())
}

fn app_builder() -> laravel::foundation::ApplicationBuilder {
    Application::configure()
        .with_env("APP_KEY", "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")
        .with_env("APP_ENV", "testing")
}

#[laravel::input]
#[validate(anyone)]
struct Inline {
    #[validate(required, JsonSchema::new(order_schema()))]
    payload: Value,
}

#[laravel::input]
#[validate(anyone)]
struct Registered {
    #[validate(required, JsonSchema::from_ref(ORDER))]
    payload: Value,
}

#[laravel::input]
#[validate(anyone)]
struct Encoded {
    #[validate(required, JsonSchema::new(order_schema()).parse_json_string(true))]
    payload: String,
}

#[laravel::input]
#[validate(anyone)]
struct Custom {
    #[validate(JsonSchema::new(order_schema()).with_message("Check :attribute.").message("Replace :attribute."))]
    payload: Value,
}

#[laravel::input]
#[validate(anyone)]
struct Upload {
    #[validate(JsonSchema::new(json!(true)).with_message("Submit JSON for :attribute."))]
    payload: UploadedFile,
}

fn request_app(provider: Option<JsonSchemaServiceProvider>) -> Application {
    app_builder()
        .with_env("JSON_SCHEMA_MAX_JSON_STRING_BYTES", "40")
        .with_env("JSON_SCHEMA_MESSAGE", "Enter a valid :attribute.")
        .with_providers(|providers| {
            if let Some(provider) = provider {
                providers.add(provider);
            }
        })
        .with_routing(|routing, _| {
            routing.api(|router| {
                router.post("/inline", async |Valid(form): Valid<Inline>| {
                    form.payload.to_string()
                });
                router.post("/registered", async |Valid(form): Valid<Registered>| {
                    form.payload.to_string()
                });
                router.post("/encoded", async |Valid(form): Valid<Encoded>| form.payload);
                router.post("/custom", async |Valid(form): Valid<Custom>| {
                    form.payload.to_string()
                });
                router.post("/upload", async |Valid(form): Valid<Upload>| {
                    form.payload.size().to_string()
                });
            });
        })
        .create()
}

#[test]
fn config_defaults_and_zero_limits() {
    let mut config = JsonSchemaConfig::default();
    assert_eq!(config.default_dialect, Draft::Draft6);
    assert_eq!(config.check_mode(), CheckMode::NORMAL);
    assert_eq!(config.security_limits(), SecurityLimits::default());
    assert_eq!(config.max_json_string_bytes, 1_048_576);
    assert_eq!(config.message, DEFAULT_VALIDATION_MESSAGE);
    assert_eq!(config.validate(), Ok(()));
    config.max_json_string_bytes = 0;
    assert_eq!(
        config.validate(),
        Err(ConfigError::ZeroLimit("JSON_SCHEMA_MAX_JSON_STRING_BYTES"))
    );
    config.max_json_string_bytes = 1;
    config.message = " \t".to_owned();
    assert_eq!(config.validate(), Err(ConfigError::EmptyMessage));
}

#[tokio::test]
async fn provider_loads_env_and_resolves_singleton_with_registered_schemas() -> laravel::Result<()> {
    let app = app_builder()
        .with_envs([
            ("JSON_SCHEMA_DEFAULT_DIALECT", META),
            ("JSON_SCHEMA_STRICT", "yes"),
            ("JSON_SCHEMA_DISABLE_FORMAT", "true"),
            ("JSON_SCHEMA_VALIDATE_SCHEMA", "true"),
            ("JSON_SCHEMA_MAX_DEPTH", "45"),
            ("JSON_SCHEMA_MAX_REF_HOPS", "24"),
            ("JSON_SCHEMA_MAX_ERRORS", "100"),
            ("JSON_SCHEMA_MAX_REGEX_PATTERN_BYTES", "1000"),
            ("JSON_SCHEMA_MAX_REGEX_COMPILED_BYTES", "100000"),
            ("JSON_SCHEMA_MAX_EVALUATION_STEPS", "10000"),
            ("JSON_SCHEMA_MAX_SCHEMA_NODES", "5000"),
            ("JSON_SCHEMA_MAX_COPIED_BYTES", "4096"),
            ("JSON_SCHEMA_MAX_JSON_STRING_BYTES", "2048"),
            ("JSON_SCHEMA_MESSAGE", "Check :attribute."),
        ])
        .with_providers(|providers| {
            providers.add(provider());
        })
        .create();
    app.boot().await?;
    let service = app.resolve::<JsonSchemaService>().await;
    assert!(std::ptr::eq(
        &*service,
        &*app.resolve::<JsonSchemaService>().await
    ));
    let config = service.config();
    assert_eq!(config.default_dialect, Draft::Draft7);
    assert_eq!(
        config.check_mode(),
        CheckMode::NORMAL | CheckMode::STRICT | CheckMode::DISABLE_FORMAT | CheckMode::VALIDATE_SCHEMA
    );
    assert_eq!(
        config.security_limits(),
        SecurityLimits::default()
            .with_max_depth(45)
            .with_max_ref_hops(24)
            .with_max_errors(100)
            .with_max_regex_pattern_bytes(1000)
            .with_max_regex_compiled_bytes(100000)
            .with_max_evaluation_steps(10000)
            .with_max_schema_nodes(5000)
            .with_max_copied_bytes(4096)
    );
    assert_eq!(config.max_json_string_bytes, 2048);
    assert_eq!(config.message, "Check :attribute.");
    assert!(service.validate_ref(&json!({"quantity": 2}), ORDER)?.is_empty());
    assert!(!service.validate_ref(&json!({"quantity": 0}), ORDER)?.is_empty());
    assert!(
        service
            .check(&json!({"quantity": 1}), &json!({"$ref": ORDER}))?
            .is_empty()
    );
    assert!(service.validate_ref(&json!({}), META).is_err());
    Ok(())
}

#[tokio::test]
async fn boot_rejects_bad_environment_and_schema_registrations() {
    for (name, value) in [
        ("JSON_SCHEMA_DEFAULT_DIALECT", "draft-unknown"),
        ("JSON_SCHEMA_STRICT", "maybe"),
        ("JSON_SCHEMA_MAX_ERRORS", "-1"),
    ] {
        let result = app_builder()
            .with_env(name, value)
            .with_providers(|providers| {
                providers.add(provider());
            })
            .try_create();
        let Err(error) = result else {
            panic!("accepted {name}");
        };
        assert!(error.to_string().contains(name));
    }

    for (name, value) in [
        ("JSON_SCHEMA_MAX_DEPTH", "0"),
        ("JSON_SCHEMA_MAX_REF_HOPS", "0"),
        ("JSON_SCHEMA_MAX_ERRORS", "0"),
        ("JSON_SCHEMA_MAX_REGEX_PATTERN_BYTES", "0"),
        ("JSON_SCHEMA_MAX_REGEX_COMPILED_BYTES", "0"),
        ("JSON_SCHEMA_MAX_EVALUATION_STEPS", "0"),
        ("JSON_SCHEMA_MAX_SCHEMA_NODES", "0"),
        ("JSON_SCHEMA_MAX_JSON_STRING_BYTES", "0"),
        ("JSON_SCHEMA_MESSAGE", "  "),
    ] {
        let result = app_builder()
            .with_env(name, value)
            .with_providers(|providers| {
                providers.add(provider());
            })
            .create()
            .boot()
            .await;
        let Err(error) = result else {
            panic!("accepted {name}");
        };
        assert_eq!(error.status().as_u16(), 500);
        assert!(format!("{error:#}").contains(name));
    }
    let result = app_builder()
        .with_providers(|providers| {
            providers.add(provider().with_schema("https://example.test/schemas/bad", json!(5)));
        })
        .create()
        .boot()
        .await;
    let Err(error) = result else {
        panic!("accepted a non-schema");
    };
    assert_eq!(error.status().as_u16(), 500);
    assert!(format!("{error:#}").contains("could not be registered"));
}

#[test]
fn service_preserves_strict_settings_and_registered_fragments() -> Result<(), SchemaError> {
    let mut config = JsonSchemaConfig::default();
    config.strict = true;
    config.default_dialect = Draft::Draft7;
    config.disable_format = true;
    let service = JsonSchemaService::new(config).with_schema(
        ORDER,
        json!({
            "definitions": {"field": {"const": 1}}
        }),
    )?;
    let uri = format!("{ORDER}#/definitions/field");
    assert!(service.validate_ref(&json!(1), &uri)?.is_empty());
    assert!(!service.validate_ref(&json!(2), &uri)?.is_empty());

    let mut value = json!("2");
    assert!(
        service
            .coerce(&mut value, &json!({"type": "integer", "const": 2}))?
            .is_empty()
    );
    assert_eq!(value, json!(2));

    let mut config = service.config().clone();
    config.validate_schema = true;
    let invalid = JsonSchemaService::new(config).with_schema(ORDER, json!({"type": 42}))?;
    assert!(!invalid.validate_ref(&json!(3), ORDER)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn http_checks_inline_and_named_json_objects_and_messages() -> laravel::Result<()> {
    let app = request_app(Some(provider()));
    app.boot().await?;
    for path in ["/api/inline", "/api/registered"] {
        app.post(path)
            .json(json!({"payload": {"quantity": 2}}))
            .await
            .assert_ok();
        app.post(path)
            .json(json!({"payload": {"quantity": "submitted-input"}}))
            .await
            .assert_unprocessable()
            .assert_see("Enter a valid payload.");
    }
    let response = app
        .post("/api/custom")
        .json(json!({"payload": "submitted-input"}))
        .await;
    response.assert_unprocessable().assert_see("Replace payload.");
    assert!(!response.text().contains("submitted-input"));
    Ok(())
}

#[tokio::test]
async fn http_parses_only_opted_in_strings_with_byte_and_depth_guards() -> laravel::Result<()> {
    let app = request_app(Some(provider()));
    app.boot().await?;
    let payload = r#"{"quantity":2}"#;
    app.post("/api/encoded")
        .json(json!({"payload": payload}))
        .await
        .assert_ok();
    app.post("/api/encoded")
        .form([("payload", payload)])
        .await
        .assert_ok();
    app.post("/api/inline")
        .json(json!({"payload": payload}))
        .await
        .assert_unprocessable();

    // JSON requests trim strings before validation, so use internal whitespace for the byte boundary.
    let boundary = format!("{{{}\"quantity\":2}}", " ".repeat(40 - payload.len()));
    assert_eq!(boundary.len(), 40);
    app.post("/api/encoded")
        .json(json!({"payload": boundary}))
        .await
        .assert_ok();
    for invalid in [
        r#"{"quantity":"#,
        r#"{"quantity":0}"#,
        &boundary.replacen('{', "{ ", 1),
    ] {
        app.post("/api/encoded")
            .json(json!({"payload": invalid}))
            .await
            .assert_unprocessable();
    }

    assert!(
        !accepts(
            JsonSchema::new(json!(true))
                .parse_json_string(true)
                .limits(SecurityLimits::default().with_max_depth(2)),
            json!("[[[0]]]")
        )
        .await
    );
    assert!(
        !accepts(
            JsonSchema::new(json!(true)).parse_json_string(true),
            json!(format!("{}0{}", "[".repeat(150), "]".repeat(150)))
        )
        .await
    );
    Ok(())
}

#[tokio::test]
async fn http_rejects_multipart_upload_as_non_json() -> laravel::Result<()> {
    let app = request_app(Some(provider()));
    app.boot().await?;
    app.post("/api/upload")
        .attach("payload", Attachment::from_data(b"{}".to_vec(), "data.json"))
        .await
        .assert_unprocessable()
        .assert_see("Submit JSON for payload.");
    Ok(())
}

async fn accepts(rule: JsonSchema, payload: Value) -> bool {
    Rules::new()
        .field("payload", [Rule::from(rule)])
        .validate(&[("payload".to_owned(), payload)].into_iter().collect())
        .await
        .is_ok()
}

#[tokio::test]
async fn standalone_checks_json_scalars_arrays_and_uses_per_rule_modes() {
    for (value, kind) in [
        (Value::Null, "null"),
        (json!(false), "boolean"),
        (json!(3), "integer"),
        (json!(3.5), "number"),
        (json!("{}"), "string"),
        (json!([1, 2]), "array"),
        (json!({"quantity": 2}), "object"),
    ] {
        assert!(
            accepts(JsonSchema::new(json!({"type": kind})), value).await,
            "{kind}"
        );
    }
    assert!(!accepts(JsonSchema::new(json!(false)), Value::Null).await);
    assert!(
        accepts(
            JsonSchema::new(json!({"format": "email"})).disable_format(true),
            json!("invalid")
        )
        .await
    );
    assert!(
        accepts(
            JsonSchema::new(json!({"type": "integer"})).check_mode(CheckMode::COERCE_TYPES),
            json!("3")
        )
        .await
    );
    assert!(
        !accepts(
            JsonSchema::new(json!({"const": 3}))
                .strict(true)
                .dialect(Draft::Draft7),
            json!(2)
        )
        .await
    );
    assert!(!accepts(JsonSchema::from_ref(ORDER), json!({"quantity": 2})).await);

    let app = request_app(None);
    app.post("/api/inline")
        .json(json!({"payload": {"quantity": 2}}))
        .await
        .assert_ok();
    app.post("/api/registered")
        .json(json!({"payload": {"quantity": 2}}))
        .await
        .assert_unprocessable();
}

#[tokio::test]
async fn rules_fail_closed_on_remote_cyclic_invalid_and_over_budget_schemas() {
    for rule in [
        JsonSchema::new(json!({"$ref": "#"})),
        JsonSchema::new(json!({"$ref": "https://unregistered.example.test/schema"})),
        JsonSchema::new(json!(23)),
        JsonSchema::new(json!({"type": 23})).validate_schema(true),
        JsonSchema::new(json!({"allOf": [{}, {}]}))
            .limits(SecurityLimits::default().with_max_evaluation_steps(1)),
    ] {
        assert!(!accepts(rule, json!({"quantity": 2})).await);
    }
}

#[tokio::test]
async fn rule_distinguishes_an_unregistered_service_from_a_failed_factory() -> laravel::Result<()> {
    let app = app_builder()
        .with_services(|services| {
            services.singleton::<JsonSchemaService, _, _>(|_| async {
                Err(laravel::abort_with(500, "Synthetic factory error"))
            });
        })
        .create();
    app.boot().await?;
    assert!(
        !app.scope(async || accepts(JsonSchema::new(json!(true)), json!(1)).await)
            .await
    );
    Ok(())
}

#[tokio::test]
async fn encoded_rule_preserves_object_wire_types() {
    let wire = json!(r#"{"$serde_json::private::Number":"123"}"#);
    assert!(
        !accepts(
            JsonSchema::new(json!({"type": "number"})).parse_json_string(true),
            wire.clone()
        )
        .await
    );
    assert!(
        accepts(
            JsonSchema::new(json!({"type": "object"})).parse_json_string(true),
            wire
        )
        .await
    );
}

#[tokio::test]
async fn rule_stops_at_first_violation_inside_a_probe() {
    let limits = SecurityLimits::default().with_max_errors(1);
    let data = json!([0, 1, 2]);
    // The failed branch must not collect three errors before reaching the successful branch.
    let rule = JsonSchema::new(json!({"anyOf": [{"items": false}, true]})).limits(limits);
    assert!(accepts(rule, data).await);
}

#[test]
fn copied_byte_limit_must_be_positive() {
    let mut config = JsonSchemaConfig::default();
    config.max_copied_bytes = 0;
    assert_eq!(
        config.validate(),
        Err(ConfigError::ZeroLimit("JSON_SCHEMA_MAX_COPIED_BYTES"))
    );
}
