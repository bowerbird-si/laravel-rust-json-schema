# Conformance

PHP is the oracle. The pinned PHP project in `php/` runs every case in `cases/` through
`justinrainbow/json-schema` 6.16.0 and writes deterministic results to `fixtures/`. Both the Rust
port and the Go port test against these committed fixtures.

```text
conformance/
├── cases/       inputs, one case per call or scenario, each with a stable id
├── php/         the Composer project pinning justinrainbow/json-schema 6.16.0
├── fixtures/    PHP's output, generated and committed, with provenance (manifest.json)
└── generate.sh  the regeneration command named in parity.toml
```

Fixture count (`[fixtures] count` in `parity.toml`) is the total number of case entries across all
JSON fixture files listed in `fixtures/manifest.json`.

Regenerate in the pinned image (`[environment] image` in `parity.toml`), then compare:

```sh
scripts/kit parity regenerate
scripts/kit parity check     # fails if the committed fixtures differ from what PHP generates
```

Never edit a fixture by hand. The `php-parity` skill describes cases, diffs and differences from PHP.

The official JSON Schema Test Suite (`json-schema-org/JSON-Schema-Test-Suite`, MIT) for Draft 3,
Draft 4, Draft 6, Draft 7, and Draft 2019-09 is also vendored with provenance in
`../third_party/json-schema-test-suite/` and executed by the Rust test suite.
