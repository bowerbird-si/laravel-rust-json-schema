# Security

Understand what `laravel-rust-json-schema` enforces for untrusted schemas and documents, and what your application must still control.

## Trust boundaries

Treat both incoming request documents and any user-supplied or tenant-supplied JSON Schema as untrusted input. Only schemas registered by your application at startup (`JsonSchemaServiceProvider::with_schema` or `SchemaStorage::add_schema`) and the embedded offline Draft 3–2019-09 meta-schemas are trusted.

See the full threat model in [`design/threat-model.md`](../design/threat-model.md) and report vulnerabilities through [`SECURITY.md`](../SECURITY.md).

## What the package enforces

- **No automatic remote or file `$ref` fetches:** external `http://`, `https://`, and `file://` URIs fail closed with `SchemaError::RemoteRetrievalDisabled` unless you explicitly install a custom `SchemaRetriever`.
- **Reference scope.** Registered and embedded namespaces reserve their fragments and anchors. Registered documents resolve references in storage. A retriever can cache aliases only within the requested resource namespace.
- **Cycle detection:** direct and indirect `$ref` cycles re-entering the same schema at the same instance pointer fail with `SchemaError::CyclicReference`.
- **Bounded evaluation and indexing:** `SecurityLimits` caps recursion depth (`64`), `$ref` hops (`64`), retained errors (`1,000`), evaluation steps (`100,000`), and indexed schema nodes (`50,000`). The limits also cap cumulative copied bytes (1 MiB) and bound index and diagnostic sizes.
- **Linear-time regular expressions:** `pattern` and `patternProperties` compile through Rust's linear-time `regex` crate with `max_regex_pattern_bytes` (`16 KiB`) and `max_regex_compiled_bytes` (`256 KiB`), preventing catastrophic backtracking ReDoS. A validation run compiles at most 128 regexes by default.
- **Numeric precision.** Decimal operands accept up to 1,024 coefficient digits and an exponent with at most five digits and magnitude at most 10,000. Larger operands return `SchemaError::LimitExceeded("numeric_precision")`.
- **Linear-time `uniqueItems`:** array uniqueness canonicalizes numbers and object keys into hashable values instead of running pairwise O(n^2) comparisons.
- **Fail-closed Laravel validation:** `JsonSchema` rejects `InputValue::File` without reading disk paths, bounds `parse_json_string(true)` to `JSON_SCHEMA_MAX_JSON_STRING_BYTES` (1 MiB) and caps parser depth at the lower of `max_depth` and 128, and rejects any operational `SchemaError` with the generic configured message. The rule stops at the first document violation and logs only a static category for operational failures.
- **Memory safety and fuzzing:** both crates enforce `#![forbid(unsafe_code)]`, deny `unwrap`/`expect` in library code, and ship libFuzzer targets (`validate_untrusted` and `parse_pointer_and_uri`) with committed seed corpora.

## What your application must still do

- **Bound HTTP request body sizes** in Laravel for Rust before payloads reach validation, especially when accepting deeply nested JSON objects or large arrays.
- **Harden any custom `SchemaRetriever`:** if you opt into external schema retrieval, enforce an explicit host/scheme allowlist, block private/loopback/link-local IP ranges after DNS resolution, disable open redirects, and apply strict response-size and timeout caps.
- **Keep `SecurityLimits` finite:** if you raise limits for large trusted schemas, use separate tighter limits on any endpoint that accepts untrusted schemas.
- **Avoid exposing raw `SchemaError` strings** directly to unauthenticated HTTP clients when validating internal schemas.
