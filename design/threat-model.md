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
- CPU, stack, and memory availability: untrusted documents and untrusted schemas must terminate in bounded time and memory without stack overflow, quadratic blowup, or catastrophic regex backtracking.
- Validation integrity: operational failures (limit exceeded, cyclic `$ref`, disabled remote retrieval, invalid JSON, unreadable or unexpected `InputValue` variants) must fail closed rather than silently passing validation.
- Confidentiality of request data and schema internals: validation errors returned to HTTP clients and `tracing` logs must not reflect raw user data, internal schema definitions, or secret values.

## Threats and mitigations

| Threat | Mitigation | Where |
| --- | --- | --- |
| SSRF or local file disclosure via remote `$ref` (`http://`, `https://`, `file://`) | External retrieval is disabled by default. Unknown external URIs return `SchemaError::RemoteRetrievalDisabled` without performing network or filesystem I/O. Only embedded offline meta-schemas and schemas explicitly registered via `SchemaStorage::add_schema` resolve by default; external loading requires opting into a custom `SchemaRetriever` implementation. | `crates/laravel-rust-json-schema-core/src/storage.rs` |
| Infinite recursion or stack exhaustion via cyclic `$ref` or deeply nested inputs/schemas | Direct and indirect `$ref` cycles re-entering the same schema at the same instance pointer fail with `SchemaError::CyclicReference`. `SecurityLimits` bounds recursion depth (`max_depth`, default 64) and reference hops (`max_ref_hops`, default 64). | `crates/laravel-rust-json-schema-core/src/validator.rs`, `crates/laravel-rust-json-schema-core/src/storage.rs` |
| Exponential CPU exhaustion via combinator DAGs (`anyOf`/`oneOf`/`allOf` + `$ref`) or huge schema graphs | Every schema node evaluation charges a per-validation step counter (`max_evaluation_steps`, default 100,000), including speculative branches and default-value expansion. Schema registration bounds total indexed JSON nodes (`max_schema_nodes`, default 50,000) and retained errors (`max_errors`, default 1,000). | `crates/laravel-rust-json-schema-core/src/validator.rs`, `crates/laravel-rust-json-schema-core/src/storage.rs` |
| ReDoS or memory exhaustion via crafted `pattern` or `patternProperties` regular expressions | Patterns are translated from ECMA-262 shorthands into Rust's linear-time `regex` engine (immune to exponential backtracking; lookaround and backreferences are rejected). Input pattern length (`max_regex_pattern_bytes`, default 16 KiB) and compiled NFA/DFA size (`max_regex_compiled_bytes`, default 256 KiB) are enforced through `RegexBuilder::size_limit` and `dfa_size_limit`. | `crates/laravel-rust-json-schema-core/src/validator.rs`, `crates/laravel-rust-json-schema-core/src/formats.rs` |
| Quadratic DoS on `uniqueItems` for large arrays | `uniqueItems` canonicalizes JSON numbers (exact decimal representation) and object key order into a hashable key so duplicate detection runs in linear time rather than pairwise O(n^2) comparisons. | `crates/laravel-rust-json-schema-core/src/scalar.rs`, `crates/laravel-rust-json-schema-core/src/validator.rs` |
| Schema cache poisoning via `$id`/`id` inside `enum`/`const` literals or retrieved resources | Subschema scanning skips `enum` and `const` value subtrees unless inside a schema-map keyword (`properties`, `patternProperties`, `definitions`, `$defs`, `dependencies`, `dependentSchemas`). Dynamically retrieved documents cannot overwrite already-registered resource URIs. | `crates/laravel-rust-json-schema-core/src/storage.rs` |
| Memory exhaustion or parser crash on raw JSON string fields or uploaded files in Laravel requests | `JsonSchema::parse_json_string(true)` is off by default and enforces `max_json_string_bytes` (default 1 MiB) before `serde_json` decoding, which itself enforces a recursion limit. `InputValue::File` is always rejected without reading from disk. | `crates/laravel-rust-json-schema/src/rule.rs`, `crates/laravel-rust-json-schema/src/config.rs` |
| Fail-open bypass or sensitive data leakage in Laravel validation responses and logs | Any `SchemaError` during rule evaluation fails validation closed with the configured generic message (`:attribute does not match the required JSON schema.`). Logs emit only the field name and a static error category string, never raw payload values or schema text. `JsonSchemaConfig::validate` rejects zero limits and blank messages at boot. | `crates/laravel-rust-json-schema/src/rule.rs`, `crates/laravel-rust-json-schema/src/config.rs`, `crates/laravel-rust-json-schema/src/provider.rs` |
| Parser panics or memory safety bugs on malformed inputs | Both library crates enforce `#![forbid(unsafe_code)]`, `#![deny(missing_docs)]`, `clippy::unwrap_used = "deny"`, and `clippy::expect_used = "deny"`. LibFuzzer targets (`validate_untrusted` and `parse_pointer_and_uri`) with committed seed corpora exercise untrusted schemas, documents, pointers, and URIs. | `Cargo.toml`, `fuzz/` |

## Assumptions

- Callers that implement a custom `SchemaRetriever` are responsible for enforcing scheme, host, IP, redirect, timeout, and response-size allowlists against SSRF.
- Laravel for Rust's HTTP request body size limits bound incoming JSON request payloads before they reach `JsonSchema`.
- Callers that validate untrusted schemas should keep `SecurityLimits` finite and avoid raising limits without reviewing memory and CPU budgets.

## Pre-release verification

Before releasing, run the independent `review-port` audit, the independent security review, all 129 PHP parity fixtures, all 7,125 official JSON Schema Test Suite cases, all 18 security tests, the adapter integration tests, and the fuzz targets over their seed corpora.
