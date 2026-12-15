#![no_main]

use laravel_rust_json_schema_core::{JsonPointer, UriResolver};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    let Ok(input) = std::str::from_utf8(input) else {
        return;
    };
    let (reference, base) = input
        .split_once('\0')
        .unwrap_or((input, "https://example.test/schemas/root.json"));
    let _ = JsonPointer::parse(reference);
    let _ = UriResolver::parse(reference);
    let _ = UriResolver::resolve(reference, base);
});
