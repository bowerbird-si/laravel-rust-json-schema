# Troubleshooting

Diagnose common `SchemaError`, `ConfigError`, and Laravel validation failures with symptom, cause, and fix.

## `SchemaError::RemoteRetrievalDisabled` on an external `$ref`

- **Symptom:** validation returns `Err(SchemaError::RemoteRetrievalDisabled(uri))` or the `JsonSchema` rule rejects a valid payload when the schema contains an `http://`, `https://`, or `file://` `$ref`.
- **Cause:** external schema retrieval is disabled by default to prevent SSRF and arbitrary local file reads.
- **Fix:** pre-register the target schema on `SchemaStorage::add_schema(uri, &schema)` or `JsonSchemaServiceProvider::new().with_schema(uri, schema)`. If you must fetch external schemas dynamically, implement `SchemaRetriever` with explicit scheme, host, IP, and size restrictions.

## `SchemaError::CyclicReference`

- **Symptom:** validation returns `Err(SchemaError::CyclicReference(_))` immediately when evaluating a schema with `$ref`.
- **Cause:** a `$ref` chain re-entered the same schema node at the exact same document instance pointer (for example `a -> b -> a` without descending into a child property or array item).
- **Fix:** break the unconditional reference loop so recursive references only occur inside child property or item subschemas (for example `"child": {"$ref": "#"}`).

## `SchemaError::LimitExceeded`

- **Symptom:** validation or `SchemaStorage::add_schema` returns `Err(SchemaError::LimitExceeded(name))`.
- **Cause:** the schema or document hit one of the `SecurityLimits` budgets (`max_depth`, `max_ref_hops`, `max_errors`, `max_copied_bytes`, `max_regex_pattern_bytes`, `max_regex_compiled_bytes`, `max_regex_compilations`, `max_evaluation_steps`, `max_schema_nodes`, or decimal precision bounds).
- **Fix:** inspect whether the input is malicious or unusually large. For legitimate large trusted schemas, raise only the specific limit via `SecurityLimits::with_*` or the matching `JSON_SCHEMA_MAX_*` environment variable.

## `SchemaError::InvalidRegex` on a pattern that worked in PCRE

- **Symptom:** a schema `pattern` or `patternProperties` key returns `SchemaError::InvalidRegex`.
- **Cause:** Rust's `regex` engine enforces linear-time matching and does not support backtracking features such as lookahead (`(?=...)`), lookbehind (`(?<=...)`), or backreferences (`\1`).
- **Fix:** rewrite the pattern without lookaround or backreferences, or combine multiple JSON Schema constraints (`allOf`, `not`, `pattern`) instead.

## Laravel `JsonSchema` rule rejects a JSON string

- **Symptom:** sending `{"metadata": "{\"source\":\"web\"}"}` fails validation against an object schema.
- **Cause:** `JsonSchema` validates `InputValue` directly by default, so a JSON-encoded string arrives as a JSON string rather than an object.
- **Fix:** chain `.parse_json_string(true)` on the `JsonSchema` rule, and ensure the string does not exceed `JSON_SCHEMA_MAX_JSON_STRING_BYTES` (default 1 MiB).

## Application boot fails with `ConfigError::ZeroLimit` or `ConfigError::EmptyMessage`

- **Symptom:** `app.boot().await` returns HTTP 500 during `JsonSchemaServiceProvider::boot`.
- **Cause:** one of the `JSON_SCHEMA_MAX_*` environment variables is set to `0`, or `JSON_SCHEMA_MESSAGE` is blank.
- **Fix:** set every limit to a positive integer and provide a non-empty message template.

## Frequently asked questions

### Does `CheckMode::VALIDATE_SCHEMA` require internet access?

No. The Draft 3, Draft 4, Draft 6, Draft 7, and Draft 2019-09 meta-schemas are embedded in `laravel-rust-json-schema-core` and served offline.

### Why do `Draft 2019-09` `$recursiveRef`, `$recursiveAnchor`, and required `$vocabulary` return `SchemaError::InvalidSchema`?

This port follows `justinrainbow/json-schema` 6.16.0, which does not implement Draft 2019-09 `$recursiveRef`, `$recursiveAnchor`, `$vocabulary`, or Draft 2020-12 cross-draft assertions. In `CheckMode::STRICT`, declaring those keywords or an unrecognized `$schema` URI fails closed with `SchemaError::InvalidSchema` rather than silently skipping constraints. All other Draft 3, Draft 4, Draft 6, Draft 7, and Draft 2019-09 keywords are verified against the official JSON Schema Test Suite.
