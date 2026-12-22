# laravel-rust-json-schema

Rust port of [`justinrainbow/json-schema`](https://github.com/jsonrainbow/json-schema): JSON Schema validation for drafts 3, 4, 6, 7, and 2019-09 in Laravel for Rust.

It validates JSON documents against Draft 3, Draft 4, Draft 6, Draft 7, and Draft 2019-09 schemas (excluding Draft 2019-09 `$recursiveRef`, `$recursiveAnchor`, and required `$vocabulary`, which fail closed in strict mode) with offline meta-schemas, `$ref` and `$anchor` resolution, format assertions, type coercion, default-value application, structured error pointers, and bounded evaluation limits. It ships a framework-free core crate (`laravel-rust-json-schema-core`) and a Laravel for Rust 0.5 adapter (`laravel-rust-json-schema`).

| If you want to… | Read |
| --- | --- |
| Install the package and validate your first payload | [Getting started](getting-started.md) |
| Configure dialects, check modes, resource limits, and messages | [Configuration](configuration.md) |
| Follow end-to-end recipes for API requests, coercion, defaults, and `$ref` registries | [Cookbook](cookbook.md) |
| Map PHP classes, check-mode constants, and exceptions to Rust | [Migrating from PHP](migrating-from-php.md) |
| Diagnose schema errors, pointer failures, or limit breaches | [Troubleshooting](troubleshooting.md) |
| Review trust boundaries, SSRF isolation, and resource budgets | [Security](security.md) |

See the [README](../README.md#differences-from-php) for every deliberate difference from the PHP package.

Community package, not affiliated with Laravel.
