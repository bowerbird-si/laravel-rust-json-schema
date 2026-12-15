#![no_main]

use laravel_rust_json_schema_core::{
    CheckMode, Draft, SchemaStorage, SecurityLimits, Validator, parse_json_bounded,
};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

fuzz_target!(|input: &[u8]| {
    let (schema, data) = match input.iter().position(|byte| *byte == 0) {
        Some(separator) => (&input[..separator], &input[separator + 1..]),
        None => input.split_at(input.len() / 2),
    };
    let limits = SecurityLimits::default();
    let parse = |bytes| {
        std::str::from_utf8(bytes)
            .ok()
            .and_then(|text| parse_json_bounded(text, limits.max_depth).ok())
    };
    let (Some(schema), Some(data)) = (parse(schema), parse(data)) else {
        return;
    };
    if let Some(text) = data.as_str() {
        let _ = parse_json_bounded(text, limits.max_depth);
    }

    const URI: &str = "https://example.test/fuzz";
    for draft in [
        Draft::Draft3,
        Draft::Draft4,
        Draft::Draft6,
        Draft::Draft7,
        Draft::Draft2019_09,
    ] {
        let mut storage = SchemaStorage::new().with_limits(limits);
        let registered = storage.add_schema(URI, &schema).is_ok();
        let mut validator = Validator::new().with_storage(storage).with_default_dialect(draft);
        for mode in [
            CheckMode::NORMAL | CheckMode::COERCE_TYPES | CheckMode::APPLY_DEFAULTS,
            CheckMode::STRICT,
            CheckMode::STRICT | CheckMode::VALIDATE_SCHEMA,
        ] {
            validator = validator.with_check_mode(mode);
            let _ = validator.validate(&mut data.clone(), Some(&schema), None);
            let mut inline = data.clone();
            if let Value::Object(object) = &mut inline {
                object.entry("$schema").or_insert_with(|| schema.clone());
            }
            let _ = validator.validate(&mut inline, None, None);
            if registered {
                let _ = validator.check_ref(&data, URI);
                let _ = validator.check_ref(&inline, URI);
            }
        }
    }
});
