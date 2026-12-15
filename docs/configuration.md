# Configuration

Configure default JSON Schema dialects, check-mode flags, resource budgets, and validation error messages via `JsonSchemaConfig` and `SecurityLimits`.

## Environment variables

`JsonSchemaServiceProvider` discovers `JsonSchemaConfig` from your application environment at boot and validates every setting before serving requests.

| Environment variable | Field | Default | Description |
| --- | --- | --- | --- |
| `JSON_SCHEMA_DEFAULT_DIALECT` | `default_dialect` | `Draft::Draft6` (`draft6`) | Fallback dialect for strict checking and meta-validation when a schema omits `$schema`. Accepts `draft3`, `draft4`, `draft6`, `draft7`, `draft2019-09`, or canonical draft URIs. |
| `JSON_SCHEMA_STRICT` | `strict` | `false` | Enables `CheckMode::STRICT` by default. |
| `JSON_SCHEMA_DISABLE_FORMAT` | `disable_format` | `false` | Disables `format` keyword assertions by default. |
| `JSON_SCHEMA_VALIDATE_SCHEMA` | `validate_schema` | `false` | Validates schemas against their offline meta-schema before checking documents. |
| `JSON_SCHEMA_MAX_DEPTH` | `max_depth` | `64` | Maximum nested schema or instance depth. |
| `JSON_SCHEMA_MAX_REF_HOPS` | `max_ref_hops` | `64` | Maximum `$ref` hops along one evaluation path. |
| `JSON_SCHEMA_MAX_ERRORS` | `max_errors` | `1000` | Maximum retained validation errors per validation run. |
| `JSON_SCHEMA_MAX_REGEX_PATTERN_BYTES` | `max_regex_pattern_bytes` | `16384` | Maximum byte length of a `pattern` or `patternProperties` regex. |
| `JSON_SCHEMA_MAX_REGEX_COMPILED_BYTES` | `max_regex_compiled_bytes` | `262144` | Maximum compiled regex size and DFA cache size in bytes. |
| `JSON_SCHEMA_MAX_EVALUATION_STEPS` | `max_evaluation_steps` | `100000` | Maximum schema evaluation steps and inner-loop work per document. |
| `JSON_SCHEMA_MAX_SCHEMA_NODES` | `max_schema_nodes` | `50000` | Maximum JSON nodes indexed per schema and retained across retrieved schemas. |
| `JSON_SCHEMA_MAX_COPIED_BYTES` | `max_copied_bytes` | `1048576` | Cumulative bytes copied for defaults and speculative branches, including string bytes, keys, and numeric text. |
| `JSON_SCHEMA_MAX_JSON_STRING_BYTES` | `max_json_string_bytes` | `1048576` | Maximum bytes decoded when `JsonSchema::parse_json_string(true)` is enabled. |
| `JSON_SCHEMA_MESSAGE` | `message` | `:attribute does not match the required JSON schema.` | Default Laravel validation error template. |

## Startup validation errors

`JsonSchemaConfig::validate` runs during `JsonSchemaServiceProvider::boot`. It rejects invalid configurations with `ConfigError`:

- `ConfigError::ZeroLimit(var)`: any numeric budget is set to `0`.
- `ConfigError::EmptyMessage`: `JSON_SCHEMA_MESSAGE` is empty or whitespace-only.

```rust
use laravel_rust_json_schema::{ConfigError, JsonSchemaConfig};

let mut config = JsonSchemaConfig::default();
config.max_depth = 0;
assert!(matches!(
    config.validate(),
    Err(ConfigError::ZeroLimit("JSON_SCHEMA_MAX_DEPTH"))
));
```

## Overriding settings per rule

Every `JsonSchema` validation rule inherits `JsonSchemaConfig` from `JsonSchemaService` and lets you override flags, dialect, limits, or message per field:

```rust
use laravel_rust_json_schema::{Draft, JsonSchema, SecurityLimits};
use serde_json::json;

let rule = JsonSchema::new(json!({"type": "object"}))
    .strict(true)
    .dialect(Draft::Draft7)
    .disable_format(false)
    .validate_schema(true)
    .limits(SecurityLimits::default().with_max_depth(16))
    .with_message("Provide a valid :attribute payload.");
```

## Core check modes

When calling `Validator::validate` directly, combine `CheckMode` flags with `|`:

- `CheckMode::NORMAL`: compatibility mode (Draft 3 and Draft 4 defaults).
- `CheckMode::STRICT`: dispatches by `$schema` or `default_dialect` (Draft 6, Draft 7, Draft 2019-09).
- `CheckMode::COERCE_TYPES`: converts compatible values in place (`"42"` -> `42`, `"true"` -> `true`).
- `CheckMode::EARLY_COERCE`: coerces on the first compatible union type instead of checking exact matches first.
- `CheckMode::APPLY_DEFAULTS`: fills missing object properties and tuple/minimum-length array elements from `default`.
- `CheckMode::ONLY_REQUIRED_DEFAULTS`: restricts default insertion to required properties.
- `CheckMode::TYPE_CAST`: treats an empty JSON array `[]` as an object.
- `CheckMode::DISABLE_FORMAT`: skips `format` assertions.
- `CheckMode::VALIDATE_SCHEMA`: checks the schema against its embedded meta-schema before validating data.
- `CheckMode::EXCEPTIONS`: stops on the first violation and returns `Err(SchemaError::ValidationFailed(error))`.
