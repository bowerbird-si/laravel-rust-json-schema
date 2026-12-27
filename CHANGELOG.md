# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.0] - 2026-12-27

Requires `laravel-rust` 0.7 (was 0.5).

### Changed

- **Breaking:** requires `laravel-rust` 0.7 (was 0.5).

### Migration from 0.3

Update your dependencies in `Cargo.toml`.

Before:

```toml
[dependencies]
laravel-rust = "0.5"
laravel-rust-json-schema = "0.3"
```

After:

```toml
[dependencies]
laravel-rust = "0.7"
laravel-rust-json-schema = "0.4"
```

If you use only `laravel-rust-json-schema-core`, update it to `"0.4"`. The core crate remains independent of Laravel.

## [0.3.0] - 2026-12-22

Requires `laravel-rust` 0.5 (was 0.4).

### Changed

- **Breaking:** requires `laravel-rust` 0.5 (was 0.4).

### Added

- A Discord community badge, a "Questions and help" contact in the issue chooser and `SUPPORT.md`.
- `LICENSES/MIT.txt`, the MIT licence text that the package kit requires next to the `NOTICE` entry of the vendored JSON Schema Test Suite.

### Fixed

- The install commands in the README and the guides name the current versions.

### Migration from 0.2

Update your dependencies in `Cargo.toml`.

Before:

```toml
[dependencies]
laravel-rust = "0.4"
laravel-rust-json-schema = "0.2"
```

After:

```toml
[dependencies]
laravel-rust = "0.5"
laravel-rust-json-schema = "0.3"
```

If you use only `laravel-rust-json-schema-core`, update it to `"0.3"`. The core crate remains independent of Laravel.

## [0.2.0] - 2026-12-17

Requires `laravel-rust` 0.4 (was 0.3).

### Changed

- **Breaking:** requires `laravel-rust` 0.4 (was 0.3).
- Framework 0.4 compatibility: fix: migrate InputValue pattern matches to accessor methods.

### Migration from 0.1

Update your dependencies in `Cargo.toml`.

Before:

```toml
[dependencies]
laravel-rust = "0.3"
laravel-rust-json-schema = "0.1"
```

After:

```toml
[dependencies]
laravel-rust = "0.4"
laravel-rust-json-schema = "0.2"
```

If you use only `laravel-rust-json-schema-core`, update it to `"0.2"`. The core crate remains independent of Laravel.

## [0.1.0] - 2026-12-15

### Added

- Framework-free `laravel-rust-json-schema-core` crate porting `justinrainbow/json-schema` 6.16.0 across JSON Schema Draft 3, Draft 4, Draft 6, Draft 7, and Draft 2019-09 (excluding Draft 2019-09 `$recursiveRef`, `$recursiveAnchor`, and required `$vocabulary`, which fail closed in strict mode).
- Offline embedded meta-schemas for Draft 3, Draft 4, Draft 6, Draft 7, and Draft 2019-09 with `CheckMode::VALIDATE_SCHEMA`.
- Full `$ref`, `$id`/`id`, `$anchor`, `JsonPointer`, `UriResolver`, and `SchemaStorage` support with trust-scoped resolution, cycle detection, and remote retrieval disabled by default.
- Type coercion (`CheckMode::COERCE_TYPES`, `CheckMode::EARLY_COERCE`), default-value application (`CheckMode::APPLY_DEFAULTS`, `CheckMode::ONLY_REQUIRED_DEFAULTS`), and format assertions (`date`, `time`, `date-time`, `utc-millisec`, `duration`, `email`, `idn-email`, `hostname`, `idn-hostname`, `ipv4`, `ipv6`, `uri`, `uri-reference`, `iri`, `iri-reference`, `uri-template`, `json-pointer`, `relative-json-pointer`, `uuid`, `regex`, `color`, `style`, `phone`).
- Bounded security controls (`SecurityLimits`) for recursion depth, `$ref` hops, evaluation steps, copied bytes, indexed schema nodes, regex pattern length, compiled regex size and count, retained errors, decimal precision, and wire-type-preserving bounded JSON string parsing.
- Laravel for Rust 0.3 adapter crate (`laravel-rust-json-schema`) providing `JsonSchemaConfig`, `JsonSchemaService`, `JsonSchemaServiceProvider`, and the fail-closed `JsonSchema` validation rule.
- 138 PHP 8.5 conformance fixtures, 7,125 official JSON Schema Test Suite cases, 41 security tests, libFuzzer targets with committed seed corpora, threat model, and user documentation (see [Migrating from PHP](docs/migrating-from-php.md)).
