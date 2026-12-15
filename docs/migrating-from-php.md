# Migrating from PHP

Map `justinrainbow/json-schema` 6.16.0 classes, check modes, error shapes, and exceptions to `laravel-rust-json-schema`, and review deliberate differences.

## Side-by-side validation example

PHP (`justinrainbow/json-schema`):

```php
<?php

use JsonSchema\Constraints\Constraint;
use JsonSchema\Validator;

$data = json_decode('{"quantity":"3"}');
$schema = json_decode('{"type":"object","properties":{"quantity":{"type":"integer","minimum":1}}}');

$validator = new Validator();
$validator->validate($data, $schema, Constraint::CHECK_MODE_COERCE_TYPES);

if (!$validator->isValid()) {
    foreach ($validator->getErrors() as $error) {
        printf("[%s] %s\n", $error['property'], $error['message']);
    }
}
```

Rust (`laravel-rust-json-schema`):

```rust
use laravel_rust_json_schema::{CheckMode, SchemaError, Validator};
use serde_json::json;

fn validate() -> Result<(), SchemaError> {
    let mut data = json!({"quantity": "3"});
    let schema = json!({
        "type": "object",
        "properties": {"quantity": {"type": "integer", "minimum": 1}}
    });

    let mut validator = Validator::new();
    validator.validate(&mut data, Some(&schema), Some(CheckMode::COERCE_TYPES))?;

    if !validator.is_valid() {
        for error in validator.errors() {
            println!("[{}] {}", error.property, error.message);
        }
    }
    Ok(())
}
```

## API mapping

| PHP (`justinrainbow/json-schema` 6.16.0) | Rust (`laravel-rust-json-schema`) |
| --- | --- |
| `JsonSchema\Validator` | `Validator` |
| `Validator::validate(&$value, $schema, $checkMode)` | `Validator::validate(&mut value, schema, check_mode)` |
| `Validator::check($value, $schema)` | `Validator::check(&value, &schema)` |
| `Validator::coerce(&$value, $schema)` | `Validator::coerce(&mut value, &schema)` |
| `Validator::isValid()` | `Validator::is_valid()` |
| `Validator::getErrors($context)` | `Validator::errors()` / `Validator::errors_for_context(ctx)` |
| `Validator::numErrors($context)` | `Validator::num_errors()` / `Validator::errors_for_context(ctx).len()` |
| `Validator::getErrorMask()` | `Validator::error_mask()` |
| `Validator::reset()` | `Validator::reset()` |
| `Constraint::CHECK_MODE_*` | `CheckMode::NORMAL`, `STRICT`, `COERCE_TYPES`, `EARLY_COERCE`, `APPLY_DEFAULTS`, `ONLY_REQUIRED_DEFAULTS`, `TYPE_CAST`, `DISABLE_FORMAT`, `VALIDATE_SCHEMA`, `EXCEPTIONS` |
| `Validator::ERROR_*` | `ErrorContext::NONE`, `DOCUMENT_VALIDATION`, `SCHEMA_VALIDATION`, `ALL` |
| `JsonSchema\ConstraintError` | `ConstraintError` (`.as_str()` returns the exact PHP identifier) |
| `JsonSchema\DraftIdentifiers` | `Draft` (`Draft3`, `Draft4`, `Draft6`, `Draft7`, `Draft2019_09`) |
| `JsonSchema\SchemaStorage` | `SchemaStorage` |
| `JsonSchema\Entity\JsonPointer` | `JsonPointer` |
| `JsonSchema\Uri\UriResolver` | `UriResolver` |
| `JsonSchema\Uri\UriRetrieverInterface` | `SchemaRetriever` trait (opt-in only) |

## Deliberate differences from PHP

1. **Remote `$ref` retrieval is off by default (`ref.remote_retrieval`):** PHP's default `UriRetriever` uses `FileGetContents` and fetches remote `http://`, `https://`, and local `file://` schemas automatically. In Rust, unknown external URIs return `SchemaError::RemoteRetrievalDisabled`. Register schemas ahead of time with `SchemaStorage::add_schema` or `JsonSchemaServiceProvider::with_schema`, or supply an allowlisted `SchemaRetriever` implementation.
2. **No `validate-json` CLI binary (`cli.validate_json`):** this repository ships library crates and Laravel validation integration only.
3. **Typed Rust API (`factory.constraint_class`, `uri.translations`, `validator.add_error`, `pointer.with_property_paths`):** runtime PHP class-map replacement (`Factory::setConstraintClass`), regex URI rewrites (`UriRetriever::setTranslation`), public error insertion (`BaseConstraint::addError`), and mutable `JsonPointer` default markers are not exposed; use typed Rust APIs, explicit `SchemaStorage` registration, and `Validator::errors()` / `errors_for_context()`.
4. **Fail-closed strict dialects and meta-validation:** in `CheckMode::STRICT`, unrecognized `$schema` URIs, Draft 2019-09 `$recursiveRef` / `$recursiveAnchor`, and required `$vocabulary` entries fail closed with `SchemaError::InvalidSchema`. `CheckMode::VALIDATE_SCHEMA` validates strictly against the embedded offline Draft 3–2019-09 meta-schemas rather than untrusted inline or external meta-schemas.
5. **Linear-time regex engine and resource limits:** `pattern` and `patternProperties` use Rust's `regex` crate with `max_regex_pattern_bytes`, `max_regex_compiled_bytes`, and `max_regex_compilations` limits. Lookaround assertions and backreferences are rejected with `SchemaError::InvalidRegex`. Depth, reference hops, copied bytes, schema nodes, retained errors, decimal precision, and evaluation steps are all bounded by `SecurityLimits`.
6. **Exact decimal arithmetic:** numeric comparisons and `multipleOf` / `divisibleBy` preserve bounded arbitrary-precision decimals instead of rounding through 64-bit floats.

## Migration traps

- **Empty PHP arrays vs JSON objects:** in PHP, `json_decode('[]', true)` produces an empty array that `CHECK_MODE_TYPE_CAST` accepts as an object. Rust preserves `[]` vs `{}` strictly in `serde_json::Value`; enable `CheckMode::TYPE_CAST` if you need empty arrays `[]` to match `type: "object"`.
- **Coercion in Laravel rules:** `JsonSchema` validates a local copy of the request input so it does not mutate the request bag. Call `JsonSchemaService::coerce` when you want the coerced `serde_json::Value`.
