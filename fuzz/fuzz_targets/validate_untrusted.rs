#![no_main]

use laravel_rust_json_schema_core::{CheckMode, Draft, SecurityLimits, Validator};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

fuzz_target!(|input: &[u8]| {
    let (schema, data) = match input.iter().position(|byte| *byte == 0) {
        Some(separator) => (&input[..separator], &input[separator + 1..]),
        None => input.split_at(input.len() / 2),
    };
    let (Ok(schema), Ok(data)) = (
        serde_json::from_slice::<Value>(schema),
        serde_json::from_slice::<Value>(data),
    ) else {
        return;
    };

    for draft in [
        Draft::Draft3,
        Draft::Draft4,
        Draft::Draft6,
        Draft::Draft7,
        Draft::Draft2019_09,
    ] {
        let mut validator = Validator::new()
            .with_default_dialect(draft)
            .with_limits(SecurityLimits::default());
        for mode in [
            CheckMode::NORMAL | CheckMode::COERCE_TYPES | CheckMode::APPLY_DEFAULTS,
            CheckMode::STRICT,
        ] {
            let _ = validator.validate(&mut data.clone(), Some(&schema), Some(mode));
        }
    }
});
