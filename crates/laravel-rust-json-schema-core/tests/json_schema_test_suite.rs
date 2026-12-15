//! Vendored JSON Schema Test Suite, including optional format assertions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use laravel_rust_json_schema_core::{CheckMode, Draft, SchemaStorage, Validator};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn files(directory: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            paths.extend(files(&path));
        } else if path.extension().is_some_and(|ext| ext == "json") {
            paths.push(path);
        }
    }
    paths.sort_unstable();
    paths
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display())))
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn skip(draft: Draft, file: &str, group: &str, test: &str) -> bool {
    // The pinned PHP implementation also excludes these Draft 2019-09 features.
    draft == Draft::Draft2019_09
        && (matches!(file, "recursiveRef.json" | "vocabulary.json")
            || matches!(
                (file, group, test),
                ("ref.json", "$ref with $recursiveAnchor", "extra items disallowed for root")
            | ("unevaluatedItems.json", "unevaluatedItems with $recursiveRef", "with no unevaluated items")
            | ("unevaluatedProperties.json", "unevaluatedProperties with $recursiveRef", "with no unevaluated properties")
            // Draft 2020-12 is outside this port. PHP skips the same optional assertion.
            | ("optional/cross-draft.json", "refs to future drafts are processed as future drafts", "first item not a string is invalid")
            ))
}

fn run(name: &str, draft: Draft) {
    let suite = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/json-schema-test-suite");
    let remotes = suite.join("remotes");
    let mut storage = SchemaStorage::new();
    for path in files(&remotes) {
        let uri = format!(
            "http://localhost:1234/{}",
            path.strip_prefix(&remotes).unwrap().display()
        );
        storage
            .add_schema(&uri, read(&path))
            .unwrap_or_else(|error| panic!("remote {uri}: {error}"));
    }
    let directory = suite.join("tests").join(name);
    let mut validator = Validator::new()
        .with_storage(storage)
        .with_default_dialect(draft)
        .with_check_mode(CheckMode::STRICT);
    let mut failures = Vec::new();
    let mut required = 0;
    let mut optional = 0;
    let mut skipped = 0;
    for path in files(&directory) {
        let file = path.strip_prefix(&directory).unwrap().to_str().unwrap();
        for group in read(&path).as_array().unwrap() {
            let description = group["description"].as_str().unwrap();
            for test in group["tests"].as_array().unwrap() {
                if skip(draft, file, description, test["description"].as_str().unwrap()) {
                    skipped += 1;
                    continue;
                }
                let expected = test["valid"].as_bool().unwrap();
                let result = validator.check(&test["data"], &group["schema"]);
                if result.as_ref().map(|_| validator.is_valid()) != Ok(expected) {
                    failures.push(format!(
                        "{file}: {description}: {} expected {expected}, got {result:?} {:?}",
                        test["description"],
                        validator.errors()
                    ));
                } else if file.starts_with("optional/") {
                    optional += 1;
                } else {
                    required += 1;
                }
            }
        }
    }
    eprintln!(
        "{name}: {required} required, {optional} optional passed, {skipped} skipped, {} failed",
        failures.len()
    );
    assert!(failures.is_empty(), "{name}\n{}", failures.join("\n"));
}

#[test]
fn draft3() {
    run("draft3", Draft::Draft3);
}

#[test]
fn draft4() {
    run("draft4", Draft::Draft4);
}

#[test]
fn draft6() {
    run("draft6", Draft::Draft6);
}

#[test]
fn draft7() {
    run("draft7", Draft::Draft7);
}

#[test]
fn draft2019_09() {
    run("draft2019-09", Draft::Draft2019_09);
}
