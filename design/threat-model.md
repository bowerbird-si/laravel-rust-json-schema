# Threat model

`laravel-rust-json-schema` validates untrusted JSON documents against schemas (which may themselves be user-supplied or untrusted) across JSON Schema Draft 3, Draft 4, Draft 6, Draft 7, and Draft 2019-09, both in the framework-free core crate (`laravel-rust-json-schema-core`) and in the Laravel for Rust 0.3 validation rule (`laravel-rust-json-schema`).

## Trust boundaries

| Trusted | Untrusted |
| --- | --- |
| Application configuration (`JsonSchemaConfig`, `SecurityLimits`, `CheckMode`, `Draft`) and schemas pre-registered via `JsonSchemaServiceProvider::with_schema` or `SchemaStorage::add_schema` | Request payloads (`InputValue` / `serde_json::Value`), JSON strings decoded via `JsonSchema::parse_json_string(true)`, and caller-supplied or tenant-supplied JSON Schema documents |
| Embedded offline Draft 3, 4, 6, 7, and 2019-09 meta-schemas shipped in `crates/laravel-rust-json-schema-core/schemas/` | External `$ref` URIs, `$id`/`id`/`$anchor` identifiers inside untrusted schemas, regular expressions in `pattern` and `patternProperties`, and deeply nested or cyclic documents |

Adversaries:

- A remote client sending deeply nested JSON, oversized JSON strings, malformed values, or uploaded files (`InputValue::File`) to a Laravel endpoint validated by `JsonSchema`.
- A tenant or API caller supplying a crafted schema containing external `http://`, `https://`, or `file://` `$ref` pointers (SSRF / local file disclosure), cyclic `$ref` chains, exponential `allOf`/`anyOf`/`oneOf` DAG bombs, catastrophic-backtracking regular expressions, huge `default` expansions, or colliding `$id` declarations.

## Assets

- Network and filesystem isolation: validating a document or indexing a schema must never initiate outbound HTTP/HTTPS requests or read local files by default.
- CPU, stack, and memory availability: untrusted documents and untrusted schemas are bounded by explicit `SecurityLimits` budgets (`max_depth`, `max_ref_hops`, `max_evaluation_steps`, `max_copied_bytes`, `max_schema_nodes`, `max_errors`, `max_regex_pattern_bytes`, `max_regex_compiled_bytes`, `max_regex_compilations`, decimal precision caps, and `max_json_string_bytes`).
- Validation integrity: operational failures (limit exceeded, cyclic `$ref`, disabled remote retrieval, unrecognized strict dialect or unsupported Draft 2019-09 keywords, invalid JSON, unreadable or unexpected `InputValue` variants) fail closed and leave `Validator::is_valid()` returning `false`.
- Confidentiality of request data and schema internals: validation errors returned to HTTP clients and `tracing` logs must not reflect raw user data, internal schema definitions, or secret values.

## Threats and mitigations

| Threat | Mitigation | Where |
| --- | --- | --- |
| SSRF or local file disclosure via remote `$ref` (`http://`, `https://`, `file://`) | External retrieval is disabled by default. Unknown external URIs return `SchemaError::RemoteRetrievalDisabled` without performing network or filesystem I/O. Only embedded offline meta-schemas and schemas explicitly registered via `SchemaStorage::add_schema` resolve by default; external loading requires opting into a custom `SchemaRetriever` implementation. | `crates/laravel-rust-json-schema-core/src/storage.rs` |
| Infinite recursion or stack exhaustion via cyclic `$ref` or deeply nested inputs/schemas | Direct and indirect `$ref` cycles re-entering the same schema at the same instance pointer fail with `SchemaError::CyclicReference`. `SecurityLimits` bounds recursion depth (`max_depth`, default 64) and reference hops (`max_ref_hops`, default 64). | `crates/laravel-rust-json-schema-core/src/validator.rs`, `crates/laravel-rust-json-schema-core/src/storage.rs` |
| Exponential CPU or memory exhaustion via combinator DAGs (`anyOf`/`oneOf`/`allOf` + `$ref`), default expansion, huge schema graphs, or long decimals | Every schema evaluation and keyword inner loop (`enum`, `uniqueItems`, `properties`, `minLength`/`maxLength`, `patternProperties`, decimal modular arithmetic) charges `max_evaluation_steps` (default 100,000). Default insertion and speculative branch clones charge cumulative bytes against `max_copied_bytes` (default 1 MiB) before allocating. Schema indexing bounds nodes (`max_schema_nodes`, default 50,000) and retained error/diagnostic size (`max_errors`, default 1,000, with truncated message previews). Decimal parsing caps coefficient digits and exponent magnitude before `BigInt` conversion. | `crates/laravel-rust-json-schema-core/src/validator.rs`, `crates/laravel-rust-json-schema-core/src/storage.rs`, `crates/laravel-rust-json-schema-core/src/scalar.rs` |
| ReDoS or memory exhaustion via crafted `pattern` or `patternProperties` regular expressions | Patterns are translated from ECMA-262 shorthands into Rust's linear-time `regex` engine (immune to exponential backtracking; lookaround and backreferences are rejected). Input pattern length (`max_regex_pattern_bytes`, default 16 KiB), compiled NFA/DFA size (`max_regex_compiled_bytes`, default 256 KiB), and aggregate compilation count (`max_regex_compilations`) are enforced; empty objects skip `patternProperties` compilation. | `crates/laravel-rust-json-schema-core/src/validator.rs`, `crates/laravel-rust-json-schema-core/src/formats.rs` |
| Quadratic DoS on `uniqueItems` for large arrays | `uniqueItems` canonicalizes JSON numbers (bounded exact decimal representation) and object key order into a hashable key while charging each element and nested node against `max_evaluation_steps`. | `crates/laravel-rust-json-schema-core/src/scalar.rs`, `crates/laravel-rust-json-schema-core/src/validator.rs` |
| Schema cache poisoning, policy shadowing, or meta-schema bypass via `$id`/`id`/`$schema` | Registered and embedded resource namespaces (including fragments and anchors) are reserved. Inline schemas cannot shadow registered or embedded resources, and `$ref` resolution stays bound to the referring document's trust scope. Custom `SchemaRetriever` documents may register aliases only within the requested resource URI and are capped in aggregate cache retention. `CheckMode::VALIDATE_SCHEMA` validates strictly against the immutable embedded meta-schemas (including boolean roots and `check_ref` roots). Subschema scanning skips `enum`/`const` literals. | `crates/laravel-rust-json-schema-core/src/storage.rs`, `crates/laravel-rust-json-schema-core/src/validator.rs` |
| Wire-type confusion, invalid UTF-8, or parser crash on raw JSON strings or uploaded files | `JsonSchema::parse_json_string(true)` is off by default, enforces `max_json_string_bytes` (default 1 MiB), and decodes through a bounded-depth wire-type-preserving RFC 8259 parser (`json.rs`, hard depth ceiling 128) so reserved-looking object keys cannot coerce objects into `serde_json` numbers. Draft 7/2019-09 `contentMediaType: "application/json"` requires valid UTF-8 and runs the same parser. `InputValue::File` is always rejected without reading from disk. | `crates/laravel-rust-json-schema-core/src/json.rs`, `crates/laravel-rust-json-schema/src/rule.rs`, `crates/laravel-rust-json-schema/src/config.rs` |
| Fail-open bypass or sensitive data leakage in Laravel validation responses and logs | The Laravel `JsonSchema` rule fails fast on the first violation and rejects any `SchemaError` closed with the configured generic message (`:attribute does not match the required JSON schema.`). Logs emit only a static error category string, never dynamic field keys, raw payloads, or schema text. `JsonSchemaConfig::validate` rejects zero limits and blank messages at boot. | `crates/laravel-rust-json-schema/src/rule.rs`, `crates/laravel-rust-json-schema/src/config.rs`, `crates/laravel-rust-json-schema/src/provider.rs` |
| Parser panics or memory safety bugs on malformed inputs | Both library crates enforce `#![forbid(unsafe_code)]`, `#![deny(missing_docs)]`, `clippy::unwrap_used = "deny"`, and `clippy::expect_used = "deny"`. LibFuzzer targets (`validate_untrusted` and `parse_pointer_and_uri`) with committed seed corpora exercise untrusted schemas, documents, pointers, and URIs. | `Cargo.toml`, `fuzz/` |

## Assumptions

- Callers that implement a custom `SchemaRetriever` are responsible for enforcing scheme, host, IP, redirect, timeout, and response-size allowlists against SSRF.
- Laravel for Rust's HTTP request body size limits bound incoming JSON request payloads before they reach `JsonSchema`.
- Callers that validate untrusted schemas should keep `SecurityLimits` finite and avoid raising limits without reviewing memory and CPU budgets.

## Pre-release verification

Before releasing, run the independent `review-port` audit, the independent security review, all 138 PHP parity fixtures, the 7,125 exercised official JSON Schema Test Suite cases, the security tests, the adapter integration tests, and the fuzz targets over their seed corpora.
