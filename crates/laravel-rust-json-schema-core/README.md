# laravel-rust-json-schema-core

Rust port of `justinrainbow/json-schema` for JSON Schema validation without a framework. It supports
Draft 3, 4, 6, 7, and 2019-09.

## Quick start

```toml
[dependencies]
laravel-rust-json-schema-core = { git = "https://github.com/bowerbird-si/laravel-rust-json-schema" }
serde_json = "1.0.157"
```

```rust
use laravel_rust_json_schema_core::{CheckMode, Draft, Validator};
use serde_json::json;

fn main() -> Result<(), laravel_rust_json_schema_core::SchemaError> {
    let mut validator = Validator::new()
        .with_check_mode(CheckMode::STRICT)
        .with_default_dialect(Draft::Draft7);

    let schema = json!({"properties": {"count": {"type": "integer"}}, "required": ["count"]});
    let errors = validator.check(&json!({"count": "three"}), &schema)?;
    assert!(!errors.is_empty());
    assert_eq!(validator.errors()[0].pointer, "/count");
    Ok(())
}
```

Use `validate` with mutable data and `CheckMode::COERCE_TYPES` or `CheckMode::APPLY_DEFAULTS` to
apply conversions and missing values in place. Use `CheckMode::VALIDATE_SCHEMA` to check the schema
itself and inspect schema errors through `errors_for_context(ErrorContext::SCHEMA_VALIDATION)`.

## PHP parity

The integration tests compare results with 129 fixtures from PHP 8.5 and justinrainbow/json-schema
6.16.0. They also run the vendored JSON Schema Test Suite for the five supported drafts.

## Differences from PHP

- The standard meta-schemas are embedded. For external references, register a resource in
  `SchemaStorage` or explicitly supply a `SchemaRetriever`. A fresh validator performs no network or
  filesystem retrieval.
- Patterns run in the Rust `regex` engine. Patterns that require lookaround or backreferences return
  `SchemaError::InvalidRegex`. Some of those constructs can still be checked for syntax by
  `format: regex`.
- Numeric equality and divisibility use exact decimal arithmetic. JSON booleans are distinct
  from numbers, and object key order does not affect equality.
- Strict `email` from Draft 4 onward checks ASCII local parts. Use `idn-email` in Draft 7 and
  2019-09 for internationalized addresses.
- Tuple defaults fill contiguous JSON array slots. PHP can also assign defaults to sparse offsets.
- Draft 2019-09 treats content keywords as annotations. Draft 7 can check base64 and JSON content.
  Draft 2019-09 dynamic recursive references and custom vocabularies are outside the current support.

## Installation and configuration

The crate requires Rust 1.99. `SecurityLimits` sets limits for evaluation, schema indexing,
references, errors, and regex compilation. Limit violations return `SchemaError::LimitExceeded`.

## Credits

The PHP reference is [justinrainbow/json-schema](https://github.com/jsonrainbow/json-schema).
Specification tests are from the [JSON Schema Test Suite](https://github.com/json-schema-org/JSON-Schema-Test-Suite).

## Status and licence

In development. MIT licensed, see [LICENSE](LICENSE) and [NOTICE](NOTICE).

Community package, not affiliated with Laravel.
