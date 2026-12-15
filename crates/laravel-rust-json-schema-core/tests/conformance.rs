//! Differential assertions against the unmodified PHP fixture files.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use laravel_rust_json_schema_core::{
    CheckMode, Draft, JsonPointer, SchemaError, SchemaStorage, UriResolver, Validator,
};
use serde_json::{Value, json};

fn verify_group(group: &str, cases: &str, fixtures: &str) {
    let inputs: Value = serde_json::from_str(cases).unwrap();
    let expected: Value = serde_json::from_str(fixtures).unwrap();
    let inputs = inputs["cases"].as_array().unwrap();
    let expected = expected["cases"].as_array().unwrap();
    assert_eq!(inputs.len(), expected.len(), "{group}: fixture count");
    let mut failures = Vec::new();
    for (input, expected) in inputs.iter().zip(expected) {
        let id = input["id"].as_str().unwrap();
        assert_eq!(input["id"], expected["id"], "{group}: fixture ID");
        let actual = actual_case(input, id);
        let mut expected = expected.clone();
        let fields = expected.as_object_mut().unwrap();
        fields.shift_remove("id");
        fields.shift_remove("ability");
        fields.shift_remove("kind");
        fields.shift_remove("input");
        if let Some(errors) = fields.get_mut("errors").and_then(Value::as_array_mut) {
            for error in errors {
                error.as_object_mut().unwrap().shift_remove("message");
            }
        }
        if actual != expected {
            failures.push(format!("{id}:\nexpected {expected}\nactual   {actual}"));
        }
    }
    eprintln!(
        "{group}: {}/{} PHP fixtures passed",
        inputs.len() - failures.len(),
        inputs.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn actual_case(input: &Value, id: &str) -> Value {
    match input["kind"].as_str() {
        Some("json_pointer") => {
            let mut parsed = JsonPointer::parse(input["input"].as_str().unwrap())
                .unwrap_or_else(|error| panic!("{id}: {error}"));
            if let Some(paths) = input["append"].as_array() {
                for path in paths {
                    parsed = parsed.with_appended_path(path.as_str().unwrap());
                }
            }
            return json!({
                "filename": parsed.filename(), "property_paths": parsed.property_paths(),
                "property_path_string": parsed.property_path_string(), "as_string": parsed.to_string(),
            });
        }
        Some("uri_resolve") => {
            let resolved =
                UriResolver::resolve(input["uri"].as_str().unwrap(), input["base"].as_str().unwrap())
                    .unwrap_or_else(|error| panic!("{id}: {error}"));
            let parsed = UriResolver::parse(&resolved).unwrap_or_else(|error| panic!("{id}: {error}"));
            return json!({
                "resolved": resolved, "scheme": parsed.scheme.unwrap_or_default(),
                "authority": parsed.authority.unwrap_or_default(), "path": parsed.path,
                "query": parsed.query.unwrap_or_default(), "fragment": parsed.fragment.unwrap_or_default(),
            });
        }
        Some(other) => panic!("{id}: unrecognized case kind {other}"),
        None => {}
    }
    let mode = input["modes"].as_array().map(|names| {
        names.iter().fold(CheckMode::empty(), |mode, name| {
            mode | match name.as_str().unwrap() {
                "normal" => CheckMode::NORMAL,
                "type_cast" => CheckMode::TYPE_CAST,
                "coerce_types" => CheckMode::COERCE_TYPES,
                "apply_defaults" => CheckMode::APPLY_DEFAULTS,
                "exceptions" => CheckMode::EXCEPTIONS,
                "disable_format" => CheckMode::DISABLE_FORMAT,
                "early_coerce" => CheckMode::EARLY_COERCE,
                "only_required_defaults" => CheckMode::ONLY_REQUIRED_DEFAULTS,
                "validate_schema" => CheckMode::VALIDATE_SCHEMA,
                "strict" => CheckMode::STRICT,
                other => panic!("{id}: unknown check mode {other}"),
            }
        })
    });
    let dialect = input["default_dialect"]
        .as_str()
        .map(|name| {
            Draft::from_constraint_name(name).unwrap_or_else(|| panic!("{id}: unknown dialect {name}"))
        })
        .unwrap_or_default();
    let mut storage = SchemaStorage::new();
    if let Some(schemas) = input["predefined_schemas"].as_object() {
        for (uri, schema) in schemas {
            storage
                .add_schema(uri, schema)
                .unwrap_or_else(|error| panic!("{id}: {error}"));
        }
    }
    let mut validator = Validator::new()
        .with_storage(storage)
        .with_default_dialect(dialect);
    let mut data = input["data"].clone();
    let schema = if input["omit_schema"] == true {
        None
    } else {
        input.get("schema")
    };
    let result = match input["method"].as_str() {
        Some("check") => validator.check(&data, schema.unwrap()),
        Some("coerce") => validator.coerce(&mut data, schema.unwrap()),
        Some("validate_twice_reset") => {
            validator
                .validate(&mut data, schema, mode)
                .unwrap_or_else(|error| panic!("{id}: {error}"));
            assert!(!validator.is_valid(), "{id}: first validation should fail");
            validator.reset();
            assert!(validator.is_valid(), "{id}: reset should clear errors");
            data = input["second_data"].clone();
            validator.validate(&mut data, schema, mode)
        }
        Some(other) => panic!("{id}: unknown method {other}"),
        None => validator.validate(&mut data, schema, mode),
    };
    if let Err(error) = &result {
        assert!(
            input["expect_exception"] == true,
            "{id}: unexpected error {error:?}"
        );
    }
    let errors: Vec<_> = validator
        .errors()
        .iter()
        .map(|error| {
            json!({
                "pointer": error.pointer, "property": error.property,
                "constraint": error.constraint.as_str(), "context": error.context.bits(),
            })
        })
        .collect();
    let exception = match &result {
        Ok(_) => None,
        Err(SchemaError::ValidationFailed(_)) => Some("ValidationException"),
        Err(SchemaError::CyclicReference(_) | SchemaError::UnresolvablePointer(_)) => {
            Some("UnresolvableJsonPointerException")
        }
        Err(error) => panic!("{id}: no PHP exception mapping for {error:?}"),
    };
    json!({
        "valid": result.is_ok() && validator.is_valid(),
        "error_mask": result.map_or(0, |mask| mask.bits()),
        "num_errors": validator.num_errors(), "errors": errors,
        "mutated_data": data, "exception": exception,
    })
}

#[test]
fn core_keywords() {
    verify_group(
        "core-keywords",
        include_str!("../../../conformance/cases/core-keywords.json"),
        include_str!("../../../conformance/fixtures/core-keywords.json"),
    );
}

#[test]
fn formats() {
    verify_group(
        "formats",
        include_str!("../../../conformance/cases/formats.json"),
        include_str!("../../../conformance/fixtures/formats.json"),
    );
}

#[test]
fn modes_coercion_defaults() {
    verify_group(
        "modes-coercion-defaults",
        include_str!("../../../conformance/cases/modes-coercion-defaults.json"),
        include_str!("../../../conformance/fixtures/modes-coercion-defaults.json"),
    );
}

#[test]
fn refs_and_pointers() {
    verify_group(
        "refs-and-pointers",
        include_str!("../../../conformance/cases/refs-and-pointers.json"),
        include_str!("../../../conformance/fixtures/refs-and-pointers.json"),
    );
}
