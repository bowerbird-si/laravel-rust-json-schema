//! Regression tests for the core validator's resource and retrieval boundaries.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use laravel_rust_json_schema_core::{
    CheckMode, Draft, SchemaError, SchemaStorage, SecurityLimits, Validator,
};
use serde_json::{Value, json};
use std::cell::Cell;
use std::sync::{Arc, Mutex};

fn assert_limit(data: &Value, schema: &Value, limits: SecurityLimits, expected: &'static str) {
    let mut validator = Validator::new().with_limits(limits);
    assert_eq!(
        validator.check(data, schema),
        Err(SchemaError::LimitExceeded(expected))
    );
}

#[test]
fn external_resources_are_offline_by_default() {
    for uri in [
        "http://example.test/schema",
        "https://example.test/schema",
        "file:///example/schema.json",
    ] {
        let schema = json!({"$ref": format!("{uri}#/$defs/number")});
        assert_eq!(
            Validator::new().check(&json!(1), &schema),
            Err(SchemaError::RemoteRetrievalDisabled(uri.into())),
        );
        let mut storage = SchemaStorage::new();
        storage
            .add_schema(uri, json!({"$defs": {"number": {"type": "number"}}}))
            .unwrap();
        assert!(
            Validator::new()
                .with_storage(storage)
                .check(&json!(1), &schema)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn explicit_retriever_gets_resource_uri_and_caches_document() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&requests);
    let storage = SchemaStorage::new().with_retriever(move |uri: &str| {
        recorded.lock().unwrap().push(uri.to_owned());
        Ok(json!({"$defs": {"number": {"type": "number"}}}))
    });
    let mut validator = Validator::new().with_storage(storage);
    for uri in [
        "http://example.test/schema",
        "https://example.test/schema",
        "file:///example/schema.json",
    ] {
        let schema = json!({"$ref": format!("{uri}#/$defs/number")});
        assert!(validator.check(&json!(1), &schema).unwrap().is_empty());
        assert!(!validator.check(&json!("no"), &schema).unwrap().is_empty());
    }
    assert_eq!(
        *requests.lock().unwrap(),
        [
            "http://example.test/schema",
            "https://example.test/schema",
            "file:///example/schema.json",
        ]
    );
}

#[test]
fn direct_and_indirect_reference_cycles_are_detected() {
    for schema in [
        json!({"$ref": "#"}),
        json!({"$defs": {"a": {"$ref": "#/$defs/a"}}, "$ref": "#/$defs/a"}),
        json!({"$defs": {"a": {"$ref": "#/$defs/b"}, "b": {"$ref": "#/$defs/a"}}, "$ref": "#/$defs/a"}),
        json!({"allOf": [{"$ref": "#"}]}),
    ] {
        assert!(matches!(
            Validator::new().check(&json!(null), &schema),
            Err(SchemaError::CyclicReference(_))
        ));
    }
    let mut storage = SchemaStorage::new();
    storage
        .add_schema("https://example.test/a", json!({"$ref": "b"}))
        .unwrap();
    storage
        .add_schema("https://example.test/b", json!({"$ref": "a"}))
        .unwrap();
    assert!(matches!(
        storage.resolve_ref("https://example.test/a"),
        Err(SchemaError::CyclicReference(_))
    ));
}

#[test]
fn recursive_schemas_can_advance_to_child_instances() {
    let schema = json!({"properties": {"child": {"$ref": "#"}}});
    let data = json!({"child": {"child": {}}});
    assert!(Validator::new().check(&data, &schema).unwrap().is_empty());
}

#[test]
fn instance_and_evaluation_depth_are_bounded() {
    let schema = json!({"properties": {"child": {"$ref": "#"}}});
    let data = json!({"child": {"child": {"child": {"child": {}}}}});
    let limits = SecurityLimits::default().with_max_depth(3);
    assert_limit(&data, &json!(true), limits, "max_depth");
    assert_limit(&json!({"child": {"child": {}}}), &schema, limits, "max_depth");
}

#[test]
fn reference_hops_are_bounded() {
    let schema = json!({"$defs": {"a": {"$ref": "#/$defs/b"}, "b": true}, "$ref": "#/$defs/a"});
    assert_limit(
        &json!(null),
        &schema,
        SecurityLimits::default().with_max_ref_hops(1),
        "max_ref_hops",
    );
}

#[test]
fn combinator_dags_charge_each_evaluation() {
    let mut defs = serde_json::Map::new();
    defs.insert("leaf".into(), json!(true));
    let mut previous = "leaf".to_owned();
    for level in 0..15 {
        let name = format!("node{level}");
        let reference = format!("#/$defs/{previous}");
        defs.insert(
            name.clone(),
            json!({"allOf": [{"$ref": reference}, {"$ref": reference}]}),
        );
        previous = name;
    }
    let schema = json!({"$defs": defs, "$ref": format!("#/$defs/{previous}")});
    assert_limit(
        &json!(null),
        &schema,
        SecurityLimits::default().with_max_evaluation_steps(200),
        "max_evaluation_steps",
    );
}

#[test]
fn assertions_and_speculative_errors_are_bounded() {
    let data = json!([0, 1, 2]);
    let limits = SecurityLimits::default().with_max_errors(2);
    for schema in [json!({"items": false}), json!({"not": {"items": false}})] {
        assert_limit(&data, &schema, limits, "max_errors");
    }
}

#[test]
fn schema_node_limit_is_enforced_on_registration_and_validation() {
    let limits = SecurityLimits::default().with_max_schema_nodes(3);
    let mut storage = SchemaStorage::new().with_limits(limits);
    let uri = "https://example.test/schema";
    storage.add_schema(uri, json!({"type": "string"})).unwrap();
    let schema = json!({"enum": [{"a": 1, "b": 2, "c": 3}]});
    assert_eq!(
        storage.add_schema(uri, &schema),
        Err(SchemaError::LimitExceeded("max_schema_nodes"))
    );
    assert_eq!(storage.get_schema(uri).unwrap(), json!({"type": "string"}));
    assert_limit(&json!(null), &schema, limits, "max_schema_nodes");
}

#[test]
fn regex_input_and_compiled_programs_are_bounded() {
    let limits = SecurityLimits::default();
    assert_limit(
        &json!("a"),
        &json!({"pattern": "abcdefghij"}),
        limits.with_max_regex_pattern_bytes(8),
        "max_regex_pattern_bytes",
    );
    assert_limit(
        &json!("a"),
        &json!({"pattern": "a{9000}"}),
        limits.with_max_regex_compiled_bytes(1024),
        "max_regex_compiled_bytes",
    );
    assert_limit(
        &json!({"a": 1}),
        &json!({"patternProperties": {"a{9000}": true}}),
        limits.with_max_regex_compiled_bytes(1024),
        "max_regex_compiled_bytes",
    );
}

#[test]
fn adversarial_patterns_use_the_bounded_regex_engine() {
    let payload = format!("{}!", "a".repeat(150_000));
    let mut validator = Validator::new();
    assert!(
        !validator
            .check(&json!(payload), &json!({"pattern": "^(a+)+$"}))
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        validator.check(&json!("aa"), &json!({"pattern": r"^(a)\1$"})),
        Err(SchemaError::InvalidRegex(_))
    ));
}

#[test]
fn unique_items_hashes_large_arrays_and_canonicalizes_numbers_and_keys() {
    let schema = json!({"uniqueItems": true});
    let mut validator = Validator::new();
    let mut values: Vec<_> = (0..35_000).map(|id| json!({"id": id, "valid": true})).collect();
    assert!(validator.check(&json!(values), &schema).unwrap().is_empty());
    values.push(json!({"valid": true, "id": 0.0}));
    assert!(!validator.check(&json!(values), &schema).unwrap().is_empty());
    assert!(!validator.check(&json!([0, -0.0]), &schema).unwrap().is_empty());
    assert!(
        validator
            .check(&json!([0, false, 1, true]), &schema)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn annotations_only_propagate_from_successful_branches() {
    let mut validator = Validator::new()
        .with_check_mode(CheckMode::STRICT)
        .with_default_dialect(Draft::Draft2019_09);
    let schema = json!({
        "anyOf": [
            {"properties": {"a": {"const": 1}}},
            {"properties": {"b": {"const": 2}}},
            {"properties": {"extra": {"const": 3}}, "required": ["missing"]},
        ],
        "unevaluatedProperties": false,
    });
    assert!(
        validator
            .check(&json!({"a": 1, "b": 2}), &schema)
            .unwrap()
            .is_empty()
    );
    assert!(
        !validator
            .check(&json!({"a": 1, "b": 2, "extra": 3}), &schema)
            .unwrap()
            .is_empty()
    );
    assert_eq!(validator.errors()[0].pointer, "/extra");
}

#[test]
fn identifiers_in_data_literals_cannot_register_resources() {
    let schema = json!({
        "$id": "https://example.test/root",
        "enum": [{"$id": "https://example.test/enum", "type": "string"}],
        "const": {"$id": "https://example.test/const", "type": "string"},
    });
    let mut storage = SchemaStorage::new();
    storage.add_schema("https://example.test/root", schema).unwrap();
    for uri in ["https://example.test/enum", "https://example.test/const"] {
        assert_eq!(
            storage.get_schema(uri),
            Err(SchemaError::RemoteRetrievalDisabled(uri.into()))
        );
    }
}

#[test]
fn embedded_meta_schemas_never_call_the_retriever() {
    let called = Arc::new(Mutex::new(Cell::new(false)));
    let flag = Arc::clone(&called);
    let mut storage = SchemaStorage::new().with_retriever(move |uri: &str| {
        flag.lock().unwrap().set(true);
        Err(SchemaError::ResourceNotFound(uri.into()))
    });
    for draft in [
        Draft::Draft3,
        Draft::Draft4,
        Draft::Draft6,
        Draft::Draft7,
        Draft::Draft2019_09,
    ] {
        assert!(storage.get_schema(draft.to_uri()).unwrap().is_object());
    }
    assert!(!called.lock().unwrap().get());
}

#[test]
fn retrieved_identifier_cannot_override_registered_resource() {
    let source = "https://example.test/remote";
    let trusted = "https://example.test/trusted";
    let mut storage =
        SchemaStorage::new().with_retriever(move |_: &str| Ok(json!({"$id": trusted, "type": "string"})));
    storage.add_schema(trusted, json!({"type": "integer"})).unwrap();
    let mut validator = Validator::new().with_storage(storage);
    assert!(
        validator
            .check(&json!("example"), &json!({"$ref": source}))
            .unwrap()
            .is_empty()
    );
    assert!(
        !validator
            .check(&json!("example"), &json!({"$ref": trusted}))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn default_expansion_charges_the_size_of_inserted_values() {
    let schema = json!({"minItems": 1000, "items": {"default": [1, 2, 3, 4, 5]}});
    let limits = SecurityLimits::default().with_max_evaluation_steps(20);
    let mut validator = Validator::new()
        .with_limits(limits)
        .with_check_mode(CheckMode::APPLY_DEFAULTS);
    let mut data = json!([]);
    assert_eq!(
        validator.validate(&mut data, Some(&schema), None),
        Err(SchemaError::LimitExceeded("max_evaluation_steps")),
    );
    assert!(data.as_array().unwrap().len() < 4);
}

#[test]
fn numeric_equality_and_multiples_preserve_large_decimal_values() {
    let repeated: Value = serde_json::from_str("[1e9223372036854775808, 10e9223372036854775807]").unwrap();
    let distinct: Value = serde_json::from_str("[1e9223372036854775808, 1e9223372036854775809]").unwrap();
    let divisor: Value = serde_json::from_str(r#"{"multipleOf": 18446744073709551617}"#).unwrap();
    let multiple: Value = serde_json::from_str("36893488147419103234").unwrap();
    let near_miss: Value = serde_json::from_str("36893488147419103233").unwrap();
    let mut validator = Validator::new();
    assert!(
        !validator
            .check(&repeated, &json!({"uniqueItems": true}))
            .unwrap()
            .is_empty()
    );
    assert!(
        validator
            .check(&distinct, &json!({"uniqueItems": true}))
            .unwrap()
            .is_empty()
    );
    assert!(validator.check(&multiple, &divisor).unwrap().is_empty());
    assert!(!validator.check(&near_miss, &divisor).unwrap().is_empty());
}
