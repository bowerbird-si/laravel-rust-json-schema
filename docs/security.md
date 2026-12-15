# Security

Understand what `laravel-rust-json-schema` enforces for untrusted schemas and documents, and what your application must still control.

## Trust boundaries

Treat both incoming request documents and any user-supplied or tenant-supplied JSON Schema as untrusted input. Only schemas registered by your application at startup (`JsonSchemaServiceProvider::with_schema` or `SchemaStorage::add_schema`) and the embedded offline Draft 3–2019-09 meta-schemas are trusted.

See the full threat model in [`design/threat-model.md`](../design/threat-model.md) and report vulnerabilities through [`SECURITY.md`](../SECURITY.md).

## What the package enforces

- **No automatic remote or file `$ref` fetches:** external `http://`, `https://`, and `file://` URIs fail closed with `SchemaError::RemoteRetrievalDisabled` unless you explicitly install a custom `SchemaRetriever`.
- **Cycle detection:** direct and indirect `$ref` cycles re-entering the same schema at the same instance pointer fail with `SchemaError::CyclicReference`.
- **Bounded evaluation and indexing:** `SecurityLimits` caps recursion depth (`64`), `$ref` hops (`64`), retained errors (`1,000`), evaluation steps (`100,000`), and indexed schema nodes (`50,000`).
- **Linear-time regular expressions:** `pattern` and `patternProperties` compile through Rust's linear-time `regex` crate with `max_regex_pattern_bytes` (`16 KiB`) and `max_regex_compiled_bytes` (`256 KiB`), preventing catastrophic backtracking ReDoS.
- **Linear-time `uniqueItems`:** array uniqueness canonicalizes numbers and object keys into hashable values instead of running pairwise O(n^2) comparisons.
- **Fail-closed Laravel validation:** `JsonSchema` rejects `InputValue::File` without reading disk paths, bounds `parse_json_string(true)` to `JSON_SCHEMA_MAX_JSON_STRING_BYTES` (`1 MiB`), and rejects any operational `SchemaError` with the generic configured message. Logs record only the field name and static error category, never raw payloads or schema text.
- **Memory safety and fuzzing:** both crates enforce `#![forbid(unsafe_code)]`, deny `unwrap`/`expect` in library code, and ship libFuzzer targets (`validate_untrusted` and `parse_pointer_and_uri`) with committed seed corpora.

## What your application must still do

- **Bound HTTP request body sizes** in Laravel for Rust before payloads reach validation, especially when accepting deeply nested JSON objects or large arrays.
- **Harden any custom `SchemaRetriever`:** if you opt into external schema retrieval, enforce an explicit host/scheme allowlist, block private/loopback/link-local IP ranges after DNS resolution, disable open redirects, and apply strict response-size and timeout caps.
- **Keep `SecurityLimits` finite:** if you raise limits for large trusted schemas, use separate tighter limits on any endpoint that accepts untrusted schemas.
- **Avoid exposing raw `SchemaError` strings** directly to unauthenticated HTTP clients when validating internal schemas.
