//! Regression tests for the core validator's resource and retrieval boundaries.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use laravel_rust_json_schema_core::{
    CheckMode, ConstraintError, Draft, ErrorContext, SchemaError, SchemaStorage, SecurityLimits, UriResolver,
    Validator, parse_json_bounded,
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
    let mut validator =
        Validator::new().with_limits(SecurityLimits::default().with_max_evaluation_steps(250_000));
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
    let repeated: Value = serde_json::from_str("[1e10000, 10e9999]").unwrap();
    let distinct: Value = serde_json::from_str("[1e9999, 1e10000]").unwrap();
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

#[test]
fn inline_aliases_cannot_shadow_registered_roots_fragments_or_anchors() {
    let trusted = "https://example.test/dependency";
    let policy = "https://example.test/policy";
    let mut storage = SchemaStorage::new();
    storage
        .add_schema(
            trusted,
            json!({
                "type": "integer",
                "$defs": {"target": {"$anchor": "target", "type": "integer"}}
            }),
        )
        .unwrap();
    for suffix in ["", "#/$defs/target", "#target"] {
        let target = format!("{trusted}{suffix}");
        storage.add_schema(policy, json!({"$ref": target})).unwrap();
        let mut validator = Validator::new().with_storage(storage.clone());
        for reference in [policy, target.as_str()] {
            let schema = json!({
                "$ref": reference,
                "$defs": {
                    "root": {"$id": trusted, "type": "string"},
                    "pointer": {"$id": format!("{trusted}#/$defs/target"), "type": "string"},
                    "anchor": {"$id": format!("{trusted}#target"), "type": "string"},
                }
            });
            assert!(validator.check(&json!(7), &schema).unwrap().is_empty());
            assert!(!validator.check(&json!("denied"), &schema).unwrap().is_empty());
        }
    }

    // An unregistered dependency must also stay out of the caller's alias scope.
    let missing = "https://example.test/unregistered";
    storage.add_schema(policy, json!({"$ref": missing})).unwrap();
    let schema = json!({"$ref": policy, "$defs": {"forged": {"$id": missing}}});
    assert_eq!(
        storage.resolve_ref_schema(&schema),
        Err(SchemaError::RemoteRetrievalDisabled(missing.into()))
    );
    assert_eq!(
        Validator::new().with_storage(storage).check(&json!(7), &schema),
        Err(SchemaError::RemoteRetrievalDisabled(missing.into()))
    );
}

#[test]
fn retrieved_aliases_stay_inside_the_requested_namespace() {
    let trusted = "https://example.test/trusted";
    let trusted_pointer = "https://example.test/trusted#/definitions/policy";
    let retrieved = "https://example.test/retrieved";
    let mut storage = SchemaStorage::new().with_retriever(move |_: &str| {
        Ok(json!({
            "$id": trusted_pointer,
            "$defs": {
                "foreign": {"$id": format!("{trusted}#added")},
                "local": {"$id": format!("{retrieved}#added"), "type": "number"}
            },
            "type": "string"
        }))
    });
    storage
        .add_schema(trusted, json!({"definitions": {"policy": {"type": "integer"}}}))
        .unwrap();
    assert_eq!(
        storage.get_schema(trusted_pointer).unwrap(),
        json!({"type": "integer"})
    );
    assert_eq!(storage.get_schema(retrieved).unwrap()["type"], "string");
    assert_eq!(
        storage.get_schema(trusted_pointer).unwrap(),
        json!({"type": "integer"})
    );
    assert!(matches!(
        storage.get_schema(&format!("{trusted}#added")),
        Err(SchemaError::UnresolvablePointer(_))
    ));
    assert_eq!(
        storage.get_schema(&format!("{retrieved}#added")).unwrap()["type"],
        "number"
    );
}

#[test]
fn retrieved_documents_share_a_cache_budget() {
    let mut storage = SchemaStorage::new()
        .with_limits(SecurityLimits::default().with_max_schema_nodes(6))
        .with_retriever(|_: &str| Ok(json!({"type": "integer"})));
    for index in 0..3 {
        assert!(
            storage
                .get_schema(&format!("https://example.test/{index}"))
                .is_ok()
        );
    }
    assert_eq!(
        storage.get_schema("https://example.test/overflow"),
        Err(SchemaError::LimitExceeded("max_cached_schema_nodes"))
    );
    assert!(storage.get_schema("https://example.test/0").is_ok());
}

#[test]
fn indexed_paths_have_a_cumulative_budget() {
    let key = "a".repeat(1_000);
    let schema = json!({"properties": {key: {"allOf": [true, true, true, true, true]}}});
    assert_limit(
        &json!({}),
        &schema,
        SecurityLimits::default().with_max_schema_nodes(20),
        "max_schema_index_bytes",
    );
}

#[test]
fn copied_bytes_cover_defaults_and_speculative_candidates() {
    let limits = SecurityLimits::default().with_max_copied_bytes(1_000);
    let text = "é".repeat(300);
    let mut validator = Validator::new()
        .with_limits(limits)
        .with_check_mode(CheckMode::APPLY_DEFAULTS);
    for schema in [
        json!({"minItems": 5, "items": {"default": text}}),
        json!({"items": [{"default": text}, {"default": text}]}),
    ] {
        let mut data = json!([]);
        assert_eq!(
            validator.validate(&mut data, Some(&schema), None),
            Err(SchemaError::LimitExceeded("max_copied_bytes"))
        );
        assert_eq!(data.as_array().unwrap().len(), 1);
    }
    let mut data = json!({});
    let schema = json!({"properties": {"a": {"default": text}, "b": {"default": text}}});
    assert_eq!(
        validator.validate(&mut data, Some(&schema), None),
        Err(SchemaError::LimitExceeded("max_copied_bytes"))
    );
    assert_eq!(data.as_object().unwrap().len(), 1);

    // One candidate costs 601 bytes, including the key and numeric token.
    let key = "k".repeat(500);
    let number: Value = serde_json::from_str(&"7".repeat(101)).unwrap();
    let data = json!({key: number});
    for schema in [json!({"anyOf": [false, true]}), json!({"oneOf": [false, true]})] {
        assert_eq!(
            validator.check(&data, &schema),
            Err(SchemaError::LimitExceeded("max_copied_bytes"))
        );
    }
}

#[test]
fn diagnostics_are_bounded_and_deduplicated_in_order() {
    let text = "é".repeat(1_000);
    let schema = json!({"allOf": [{"const": text}, {"const": text}, {"enum": [text]}]});
    let mut validator = Validator::new();
    validator.check(&json!(0), &schema).unwrap();
    assert_eq!(
        validator
            .errors()
            .iter()
            .map(|error| error.constraint)
            .collect::<Vec<_>>(),
        [
            ConstraintError::Const,
            ConstraintError::Enum,
            ConstraintError::AllOf
        ]
    );
    assert!(validator.errors().iter().all(|error| error.message.len() <= 256));
    let key = "%".repeat(400);
    assert_limit(
        &json!({key.clone(): 1}),
        &json!({"properties": {key: false}}),
        SecurityLimits::default().with_max_errors(1),
        "max_diagnostic_bytes",
    );
}

#[test]
fn evaluation_budget_charges_keyword_inner_loops() {
    let properties = (0..20)
        .map(|id| (format!("p{id}"), json!(true)))
        .collect::<serde_json::Map<_, _>>();
    let data = json!({
        "a": 0, "b": 0, "c": 0, "d": 0, "e": 0,
        "f": 0, "g": 0, "h": 0, "i": 0, "j": 0
    });
    let cases = [
        (json!(-1), json!({"enum": (0..20).collect::<Vec<_>>()})),
        (
            json!([{"nested": [1, 2, 3, 4, 5, 6, 7, 8, 9]}]),
            json!({"uniqueItems": true}),
        ),
        (json!({}), json!({"properties": properties})),
        (json!("é".repeat(1_300)), json!({"minLength": 1})),
        (data, json!({"patternProperties": {"^z": true}})),
    ];
    for (data, schema) in cases {
        assert_limit(
            &data,
            &schema,
            SecurityLimits::default().with_max_evaluation_steps(8),
            "max_evaluation_steps",
        );
    }
}

#[test]
fn regex_compilation_is_bounded_across_patterns_and_skipped_for_empty_maps() {
    let limits = SecurityLimits::default().with_max_regex_compilations(2);
    let schema = json!({"patternProperties": {"^a": true, "^b": true, "^c": true}});
    assert_limit(&json!({"z": 0}), &schema, limits, "max_regex_compilations");
    let mut validator = Validator::new().with_limits(limits);
    assert!(validator.check(&json!({}), &schema).unwrap().is_empty());
    assert!(
        validator
            .check(&json!({}), &json!({"patternProperties": {"[": true}}))
            .unwrap()
            .is_empty()
    );
    assert!(
        validator
            .check(
                &json!("a"),
                &json!({"allOf": [
                    {"pattern": "^a"}, {"pattern": "^a"}, {"pattern": "^a"}
                ]})
            )
            .unwrap()
            .is_empty()
    );
}

#[test]
fn decimal_limits_apply_to_operands_and_modular_work() {
    let mut validator = Validator::new();
    for raw in ["1e999999999".into(), "1e-10001".into(), "8".repeat(1_025)] {
        let oversized: Value = serde_json::from_str(&raw).unwrap();
        for (data, schema) in [
            (json!(2), json!({"multipleOf": oversized})),
            (oversized.clone(), json!({"divisibleBy": 2})),
            (json!(2), json!({"minimum": oversized})),
            (json!(2), json!({"enum": [oversized]})),
            (json!([{"nested": oversized}]), json!({"uniqueItems": true})),
        ] {
            assert_eq!(
                validator.check(&data, &schema),
                Err(SchemaError::LimitExceeded("numeric_precision"))
            );
        }
    }
    let value: Value = serde_json::from_str("1e10000").unwrap();
    assert_limit(
        &value,
        &json!({"multipleOf": 3}),
        SecurityLimits::default().with_max_evaluation_steps(4),
        "max_evaluation_steps",
    );
}

#[test]
fn encoded_json_requires_utf8_and_preserves_wire_types() {
    for draft in [Draft::Draft7, Draft::Draft2019_09] {
        let mut validator = Validator::new()
            .with_check_mode(CheckMode::STRICT)
            .with_default_dialect(draft);
        let schema = json!({"contentEncoding": "base64", "contentMediaType": "application/json"});
        assert!(!validator.check(&json!("Iv8i"), &schema).unwrap().is_empty()); // quote, invalid UTF-8 byte, quote
        assert_eq!(
            validator.errors()[0].constraint,
            ConstraintError::ContentMediaType
        );
        assert!(validator.check(&json!("e30="), &schema).unwrap().is_empty());
        assert!(
            !validator
                .check(&json!("abc"), &json!({"contentMediaType": "text/plain"}))
                .unwrap()
                .is_empty()
        );
    }

    let wire = r#"{"$serde_json::private::Number":"123","items":["é",1e10000,true,null]}"#;
    let value = parse_json_bounded(wire, 3).unwrap();
    assert_eq!(value["$serde_json::private::Number"], "123");
    assert!(value["items"][1].is_number());
    assert_eq!(
        parse_json_bounded(wire, 1),
        Err(SchemaError::LimitExceeded("max_depth"))
    );
    for malformed in ["[1,]", "01", "1e+", "1 2", "+2", "{\"a\": 0,}", "\"\\x\""] {
        assert!(parse_json_bounded(malformed, 64).is_err(), "{malformed}");
    }
}

#[test]
fn meta_validation_uses_only_embedded_drafts_and_checks_boolean_and_reference_roots() {
    let meta = Draft::Draft7.to_uri();
    let malformed = json!({"$id": meta, "$schema": meta, "minLength": -1});
    let target = "https://example.test/invalid";
    let reference = "https://example.test/reference";
    let mut storage = SchemaStorage::new();
    storage.add_schema(meta, json!(true)).unwrap();
    storage.add_schema(target, &malformed).unwrap();
    storage.add_schema(reference, json!({"$ref": target})).unwrap();
    let boolean = "https://example.test/boolean";
    let legacy = "https://example.test/legacy";
    storage.add_schema(boolean, json!(true)).unwrap();
    storage
        .add_schema(
            legacy,
            json!({"$schema": Draft::Draft4.to_uri(), "$ref": boolean}),
        )
        .unwrap();
    let mut validator = Validator::new()
        .with_storage(storage)
        .with_default_dialect(Draft::Draft4)
        .with_check_mode(CheckMode::VALIDATE_SCHEMA);
    for result in [
        validator.check(&json!("a"), &malformed),
        validator.check(&json!("a"), &json!(true)),
        validator.check_ref(&json!("a"), target),
        validator.check_ref(&json!("a"), reference),
    ] {
        assert!(result.unwrap().contains(ErrorContext::SCHEMA_VALIDATION));
    }
    for dialect in [json!({"type": "object"}), json!(target), json!(null)] {
        assert!(matches!(
            validator.check(&json!(null), &json!({"$schema": dialect})),
            Err(SchemaError::InvalidSchema(_))
        ));
    }
    let mut validator = validator.with_default_dialect(Draft::Draft7);
    assert!(
        validator
            .check_ref(&json!(null), legacy)
            .unwrap()
            .contains(ErrorContext::SCHEMA_VALIDATION)
    );
    assert!(validator.check(&json!(null), &json!(true)).unwrap().is_empty());
    assert_eq!(
        validator.check(&json!(null), &json!(false)).unwrap(),
        ErrorContext::DOCUMENT_VALIDATION
    );
}

#[test]
fn inline_aliases_cannot_shadow_embedded_meta_schema_fragments() {
    let base = Draft::Draft7.without_fragment();
    let mut validator = Validator::new();
    for (suffix, data) in [("", json!([])), ("#/definitions/nonNegativeInteger", json!(-1))] {
        let uri = format!("{base}{suffix}");
        let schema = json!({"$ref": uri, "$defs": {"shadow": {"$id": uri}}});
        assert!(!validator.check(&data, &schema).unwrap().is_empty());
    }
    let schema = json!({"$ref": format!("{base}#unregistered"), "$defs": {"shadow": {"$id": format!("{base}#unregistered")}}});
    assert!(matches!(
        validator.check(&json!(null), &schema),
        Err(SchemaError::UnresolvablePointer(_))
    ));
}

#[test]
fn strict_rejects_unknown_dialects_and_unsupported_2019_keywords() {
    let mut validator = Validator::new()
        .with_check_mode(CheckMode::STRICT)
        .with_default_dialect(Draft::Draft2019_09);
    for schema in [
        json!({"$schema": "https://example.test/unknown"}),
        json!({"$schema": {}}),
        json!({"$defs": {"nested": {"$schema": 0}}}),
    ] {
        assert_eq!(
            validator.check(&json!(1), &schema),
            Err(SchemaError::InvalidSchema(
                "unsupported or invalid $schema dialect".into()
            ))
        );
    }
    for schema in [
        json!({"$recursiveRef": "#"}),
        json!({"$recursiveAnchor": false}),
        json!({"$vocabulary": {"https://example.test/required": true}}),
    ] {
        assert!(matches!(
            validator.check(&json!(1), &schema),
            Err(SchemaError::InvalidSchema(_))
        ));
    }
    assert!(
        validator
            .check(
                &json!(1),
                &json!({"$vocabulary": {"https://example.test/optional": false}})
            )
            .unwrap()
            .is_empty()
    );
}

#[test]
fn coercion_honors_flags_and_preserves_exact_numeric_strings() {
    let mut validator = Validator::new().with_check_mode(CheckMode::STRICT | CheckMode::VALIDATE_SCHEMA);
    let mut data = json!("18446744073709551617.01");
    let minimum: Value = serde_json::from_str("18446744073709551617.01").unwrap();
    assert!(
        validator
            .coerce(&mut data, &json!({"type": "number", "minimum": minimum}))
            .unwrap()
            .is_empty()
    );
    assert_eq!(data.as_number().unwrap().as_str(), "18446744073709551617.01");
    assert!(matches!(
        validator.coerce(&mut json!("12"), &json!({"$schema": "unknown"})),
        Err(SchemaError::InvalidSchema(_))
    ));
    assert!(
        validator
            .coerce(&mut json!("12"), &json!({"minLength": -1}))
            .unwrap()
            .contains(ErrorContext::SCHEMA_VALIDATION)
    );
    assert_eq!(
        validator.coerce(&mut json!("1e999999999"), &json!({"type": "number"})),
        Err(SchemaError::LimitExceeded("numeric_precision"))
    );
}

#[test]
fn modern_any_of_annotates_only_branches_valid_for_the_committed_value() {
    let mut validator = Validator::new().with_default_dialect(Draft::Draft2019_09);
    let mut data = json!({"a": "2", "b": 3});
    let schema = json!({"anyOf": [
        {"properties": {"a": {"type": "integer"}}},
        {"properties": {"a": {"type": "string"}, "b": true}}
    ], "unevaluatedProperties": false});
    assert!(
        !validator
            .validate(
                &mut data,
                Some(&schema),
                Some(CheckMode::STRICT | CheckMode::COERCE_TYPES)
            )
            .unwrap()
            .is_empty()
    );
    assert_eq!(data, json!({"a": 2, "b": 3}));
    assert_eq!(validator.errors()[0].pointer, "/b");

    let mut data = json!({"b": 3});
    let schema = json!({"anyOf": [
        {"properties": {"a": {"default": 2}}},
        {"properties": {"a": {"default": "other", "type": "string"}, "b": true}}
    ], "unevaluatedProperties": false});
    assert!(
        !validator
            .validate(
                &mut data,
                Some(&schema),
                Some(CheckMode::STRICT | CheckMode::APPLY_DEFAULTS)
            )
            .unwrap()
            .is_empty()
    );
    assert_eq!(data, json!({"a": 2, "b": 3}));
    assert_eq!(validator.errors()[0].pointer, "/b");
}

#[test]
fn validator_state_reports_operational_failures_and_filters_contexts() {
    let mut validator = Validator::new().with_check_mode(CheckMode::VALIDATE_SCHEMA);
    let schema = json!({"minLength": -1, "type": "string"});
    assert_eq!(
        validator.check(&json!(0), &schema).unwrap(),
        ErrorContext::DOCUMENT_VALIDATION | ErrorContext::SCHEMA_VALIDATION
    );
    for context in [ErrorContext::DOCUMENT_VALIDATION, ErrorContext::SCHEMA_VALIDATION] {
        let errors = validator.errors_for_context(context);
        assert!(!errors.is_empty() && errors.len() < validator.num_errors());
        assert!(errors.iter().all(|error| error.context == context));
    }
    for run in [
        Validator::check_ref(&mut validator, &json!(null), "missing"),
        Validator::check(&mut validator, &json!(null), &json!(42)),
        Validator::coerce(&mut validator, &mut json!(null), &json!(42)),
        Validator::validate(&mut validator, &mut json!(null), None, None),
    ] {
        assert!(run.is_err());
    }
    assert!(validator.errors().is_empty());
    assert!(!validator.is_valid());
    validator.reset();
    assert!(validator.is_valid());
    assert!(validator.check_ref(&json!(null), "missing").is_err());
    assert!(!validator.is_valid());
    assert!(
        validator
            .check(&json!("a"), &json!({"type": "string"}))
            .unwrap()
            .is_empty()
    );
    assert!(validator.is_valid());
}

#[test]
fn storage_helpers_and_uri_validation_work_directly() {
    let uri = "https://example.test/schema";
    let mut storage = SchemaStorage::new();
    let schema = json!({"$defs": {"child": {"type": "integer"}}});
    storage.add_schema(uri, &schema).unwrap();
    assert_eq!(storage.get_schema(uri).unwrap(), schema);
    assert_eq!(
        storage
            .resolve_ref_schema(&json!({"$ref": format!("{uri}#/$defs/child")}))
            .unwrap(),
        json!({"type": "integer"})
    );
    assert!(UriResolver::is_valid(uri));
    assert!(!UriResolver::is_valid("http://[bogus"));
}

#[test]
fn strict_rejects_unknown_dialects_on_registered_roots_and_fragments() {
    let unknown_root = "https://example.test/unknown-root";
    let unused_bad_def = "https://example.test/unused-bad-def";
    let mut storage = SchemaStorage::new();
    storage
        .add_schema(
            unknown_root,
            json!({
                "$schema": "https://example.test/unknown",
                "$defs": { "leaf": { "type": "string" } }
            }),
        )
        .unwrap();
    storage
        .add_schema(
            unused_bad_def,
            json!({
                "$schema": Draft::Draft2019_09.to_uri(),
                "$defs": { "unused": { "$schema": "https://example.test/unknown" } },
                "type": "string"
            }),
        )
        .unwrap();

    let mut strict = Validator::new()
        .with_storage(storage.clone())
        .with_default_dialect(Draft::Draft2019_09)
        .with_check_mode(CheckMode::STRICT);
    for uri in [
        unknown_root.to_owned(),
        format!("{unknown_root}#/$defs/leaf"),
        unused_bad_def.to_owned(),
    ] {
        assert_eq!(
            strict.check_ref(&json!("ok"), &uri),
            Err(SchemaError::InvalidSchema(
                "unsupported or invalid $schema dialect".into()
            )),
            "expected strict failure for {uri}"
        );
    }
    assert_eq!(
        strict.check(
            &json!("ok"),
            &json!({"$ref": format!("{unknown_root}#/$defs/leaf")})
        ),
        Err(SchemaError::InvalidSchema(
            "unsupported or invalid $schema dialect".into()
        ))
    );
    assert_eq!(
        strict.check(&json!("ok"), &json!({"$ref": unused_bad_def})),
        Err(SchemaError::InvalidSchema(
            "unsupported or invalid $schema dialect".into()
        ))
    );

    let mut compat = Validator::new()
        .with_storage(storage)
        .with_default_dialect(Draft::Draft2019_09);
    assert!(
        compat
            .check_ref(&json!("ok"), &format!("{unknown_root}#/$defs/leaf"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn validate_schema_checks_nested_external_refs_and_preserves_errors_in_combinators() {
    let bad = "https://example.test/bad-external";
    let custom = "https://example.test/custom-external";
    let cyclic = "https://example.test/cyclic-external";
    let mut storage = SchemaStorage::new();
    storage
        .add_schema(bad, json!({"type": "string", "minLength": -1}))
        .unwrap();
    storage
        .add_schema(
            custom,
            json!({"custom": {"sub": {"type": "string", "minLength": -2}}}),
        )
        .unwrap();
    storage
        .add_schema(
            cyclic,
            json!({
                "type": "object",
                "properties": { "next": { "$ref": cyclic } }
            }),
        )
        .unwrap();

    let mut validator = Validator::new()
        .with_storage(storage)
        .with_default_dialect(Draft::Draft7)
        .with_check_mode(CheckMode::VALIDATE_SCHEMA);

    let prop_schema = json!({"properties": {"item": {"$ref": bad}}});
    let mask = validator.check(&json!({"item": "ok"}), &prop_schema).unwrap();
    assert!(mask.contains(ErrorContext::SCHEMA_VALIDATION));
    assert!(
        validator
            .errors_for_context(ErrorContext::SCHEMA_VALIDATION)
            .iter()
            .any(|error| error.pointer == "/minLength")
    );

    let custom_schema = json!({"properties": {"item": {"$ref": format!("{custom}#/custom/sub")}}});
    assert!(
        validator
            .check(&json!({"item": "ok"}), &custom_schema)
            .unwrap()
            .contains(ErrorContext::SCHEMA_VALIDATION)
    );

    for combinator_schema in [
        json!({"anyOf": [{"$ref": bad}, true]}),
        json!({"not": {"$ref": bad}}),
    ] {
        assert!(
            validator
                .check(&json!(123), &combinator_schema)
                .unwrap()
                .contains(ErrorContext::SCHEMA_VALIDATION)
        );
    }

    assert!(
        validator
            .check(
                &json!({"next": {"next": {}}}),
                &json!({"properties": {"next": {"$ref": cyclic}}})
            )
            .unwrap()
            .is_empty()
    );
}

#[test]
fn step_budget_charges_dependencies_type_unions_tuples_and_patterns() {
    let mut limits = SecurityLimits::default();
    limits.max_evaluation_steps = 10;
    let mut tight = Validator::new()
        .with_default_dialect(Draft::Draft7)
        .with_limits(limits);

    let deps: serde_json::Map<String, Value> =
        (0..20).map(|index| (format!("k{index}"), json!(["a"]))).collect();
    assert_eq!(
        tight.check(&json!({}), &json!({"dependencies": deps})),
        Err(SchemaError::LimitExceeded("max_evaluation_steps"))
    );

    let reqs: Vec<Value> = (0..20).map(|index| json!(format!("r{index}"))).collect();
    assert_eq!(
        tight.check(
            &json!({"trigger": 1}),
            &json!({"dependencies": {"trigger": reqs}})
        ),
        Err(SchemaError::LimitExceeded("max_evaluation_steps"))
    );

    let union: Vec<Value> = (0..20).map(|_| json!("integer")).collect();
    assert_eq!(
        tight.check(&json!("text"), &json!({"type": union})),
        Err(SchemaError::LimitExceeded("max_evaluation_steps"))
    );

    let long_tuple: Vec<Value> = (0..20).map(|i| json!(i)).collect();
    assert_eq!(
        tight.check(
            &Value::Array(long_tuple),
            &json!({"items": [{"type": "integer"}]})
        ),
        Err(SchemaError::LimitExceeded("max_evaluation_steps"))
    );

    let long_text = "a".repeat(4096);
    assert_eq!(
        tight.check(&json!(long_text), &json!({"pattern": "^a+$"})),
        Err(SchemaError::LimitExceeded("max_evaluation_steps"))
    );
}

#[test]
fn content_media_type_validates_syntax_and_honors_budgets() {
    let mut limits = SecurityLimits::default();
    limits.max_depth = 4;
    limits.max_evaluation_steps = 32;
    let mut validator = Validator::new()
        .with_default_dialect(Draft::Draft7)
        .with_check_mode(CheckMode::STRICT)
        .with_limits(limits);
    let schema = json!({"contentMediaType": "application/json"});
    assert!(
        validator
            .check(
                &json!(r#"{"a":[1,-2.5e+3,true,false,null,"\uD83D\uDE00"]}"#),
                &schema
            )
            .unwrap()
            .is_empty()
    );
    for malformed in [
        "[1,]",
        "01",
        "\"\\uD800\"",
        "\"\\uDC00\"",
        "\"\\uD800\\u0041\"",
        "\"a\nb\"",
        "{} trailing",
    ] {
        let mask = validator.check(&json!(malformed), &schema).unwrap();
        assert!(!mask.is_empty(), "expected invalid JSON for {malformed}");
        assert_eq!(
            validator.errors()[0].constraint,
            ConstraintError::ContentMediaType
        );
    }
    assert_eq!(
        validator.check(&json!("[[[[[[]]]]]]"), &schema),
        Err(SchemaError::LimitExceeded("max_depth"))
    );
    let dense = format!("[{}]", vec!["0"; 40].join(","));
    assert_eq!(
        validator.check(&json!(dense), &schema),
        Err(SchemaError::LimitExceeded("max_evaluation_steps"))
    );
}

#[test]
fn modern_any_of_rechecks_all_branches_after_mutation() {
    let mut validator = Validator::new().with_default_dialect(Draft::Draft2019_09);
    let mut data = json!({"b": 3});
    let schema = json!({
        "anyOf": [
            {"properties": {"a": {"default": 2}}},
            {"required": ["a"], "properties": {"b": true}}
        ],
        "unevaluatedProperties": false
    });
    assert!(
        validator
            .validate(
                &mut data,
                Some(&schema),
                Some(CheckMode::STRICT | CheckMode::APPLY_DEFAULTS)
            )
            .unwrap()
            .is_empty()
    );
    assert_eq!(data, json!({"a": 2, "b": 3}));
}

#[test]
fn with_retriever_clears_cached_retrieved_documents_and_aliases() {
    let uri = "https://example.test/policy";
    let anchor = "https://example.test/policy#target";
    let mut storage = SchemaStorage::new().with_retriever(move |requested: &str| {
        if requested == uri {
            Ok(json!({
                "$id": uri,
                "$defs": { "t": { "$anchor": "target", "type": "string" } },
                "type": "string"
            }))
        } else {
            Err(SchemaError::RemoteRetrievalDisabled(requested.into()))
        }
    });
    assert_eq!(storage.get_schema(anchor).unwrap()["type"], "string");

    let mut updated = storage.with_retriever(move |requested: &str| {
        if requested == uri {
            Ok(json!({
                "$id": uri,
                "$defs": { "t": { "$anchor": "target", "type": "integer" } },
                "type": "integer"
            }))
        } else {
            Err(SchemaError::RemoteRetrievalDisabled(requested.into()))
        }
    });
    assert_eq!(updated.get_schema(anchor).unwrap()["type"], "integer");

    let mut validator = Validator::new().with_storage(updated);
    let by_root = json!({"$ref": uri});
    let by_anchor = json!({"$ref": anchor});
    assert!(!validator.check(&json!("ok"), &by_root).unwrap().is_empty());
    assert!(validator.check(&json!(42), &by_root).unwrap().is_empty());
    assert!(!validator.check(&json!("ok"), &by_anchor).unwrap().is_empty());
    assert!(validator.check(&json!(42), &by_anchor).unwrap().is_empty());
}
