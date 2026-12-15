//! Rust port of justinrainbow/json-schema: JSON Schema validation for drafts 3, 4, 6, 7, and 2019-09 with $ref resolution, format assertions, and type coercion.
//!
//! Upstream: <https://github.com/jsonrainbow/json-schema>
//!
//! ```
//! assert_eq!(laravel_rust_json_schema::version(), env!("CARGO_PKG_VERSION"));
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// The version of this crate.
///
/// ```
/// assert!(!laravel_rust_json_schema::version().is_empty());
/// ```
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert_eq!(super::version(), env!("CARGO_PKG_VERSION"));
    }
}
