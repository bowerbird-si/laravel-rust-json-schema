//! Framework-free port of the PHP `JsonSchema` validator.
//!
//! ```
//! use laravel_rust_json_schema_core::Validator;
//! use serde_json::json;
//!
//! let mut validator = Validator::new();
//! let result = validator.check(&json!(3), &json!({"minimum": 1}))?;
//! assert!(result.is_empty());
//! # Ok::<(), laravel_rust_json_schema_core::SchemaError>(())
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod formats;
mod json;
mod options;
mod pointer;
mod scalar;
mod storage;
mod uri;
mod validator;

pub use json::parse_json_bounded;
pub use options::{
    CheckMode, ConstraintError, Draft, ErrorContext, SchemaError, SecurityLimits, ValidationError,
};
pub use pointer::JsonPointer;
pub use storage::{SchemaRetriever, SchemaStorage};
pub use uri::{UriParts, UriResolver};
pub use validator::Validator;
