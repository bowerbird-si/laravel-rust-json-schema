//! Vendored JSON Schema Test Suite, including optional format assertions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use laravel_rust_json_schema_core::{
    CheckMode, ConstraintError, Draft, SchemaError, SchemaStorage, Validator,
};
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

// Keep exercising these cases with the package's stricter or PHP-compatible expectations.
fn draft2019_difference(
    file: &str,
    group: &str,
    test: &str,
    result: &Result<laravel_rust_json_schema_core::ErrorContext, SchemaError>,
    validator: &Validator,
) -> Option<bool> {
    let keyword = match (file, group) {
        ("optional/cross-draft.json", "refs to future drafts are processed as future drafts") => {
            return Some(
                matches!(result, Err(SchemaError::InvalidSchema(message)) if message == "unsupported or invalid $schema dialect"),
            );
        }
        ("ref.json", "$ref with $recursiveAnchor")
        | ("unevaluatedItems.json", "unevaluatedItems with $recursiveRef")
        | ("unevaluatedProperties.json", "unevaluatedProperties with $recursiveRef") => "$recursiveAnchor",
        ("content.json", _) => {
            let constraint = match test {
                "an invalid JSON document; validates true"
                | "a validly-encoded invalid JSON document; validates true" => {
                    ConstraintError::ContentMediaType
                }
                "an invalid base64 string (% is not a valid character); validates true"
                | "an invalid base64 string that is valid JSON; validates true" => {
                    ConstraintError::ContentEncoding
                }
                _ => return None,
            };
            return Some(
                result.is_ok()
                    && validator.errors().len() == 1
                    && validator.errors()[0].constraint == constraint,
            );
        }
        _ => return None,
    };
    Some(
        matches!(result, Err(SchemaError::InvalidSchema(message)) if message == &format!("unsupported Draft 2019-09 keyword {keyword}")),
    )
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
    let mut differences = 0;
    for path in files(&directory) {
        let file = path.strip_prefix(&directory).unwrap().to_str().unwrap();
        for group in read(&path).as_array().unwrap() {
            let description = group["description"].as_str().unwrap();
            for test in group["tests"].as_array().unwrap() {
                let test_name = test["description"].as_str().unwrap();
                if skip(draft, file, description, test_name) {
                    skipped += 1;
                    continue;
                }
                let expected = test["valid"].as_bool().unwrap();
                let result = validator.check(&test["data"], &group["schema"]);
                if draft == Draft::Draft2019_09
                    && let Some(matches_policy) =
                        draft2019_difference(file, description, test_name, &result, &validator)
                {
                    if matches_policy {
                        differences += 1;
                    } else {
                        failures.push(format!("{file}: {description}: {test_name}: expected the port's explicit policy, got {result:?} {:?}", validator.errors()));
                    }
                    continue;
                }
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
        "{name}: {required} required, {optional} optional passed, {skipped} skipped, {differences} intentional differences verified, {} failed",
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
