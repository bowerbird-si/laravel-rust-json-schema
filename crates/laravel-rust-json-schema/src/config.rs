use std::str::FromStr;

use laravel::config::{Env, Section};

use crate::{CheckMode, Draft, SecurityLimits};

/// Default Laravel message for a failed PHP `JsonSchema\Validator` check.
///
/// ```
/// use laravel_rust_json_schema::DEFAULT_VALIDATION_MESSAGE;
/// assert!(DEFAULT_VALIDATION_MESSAGE.contains(":attribute"));
/// ```
pub const DEFAULT_VALIDATION_MESSAGE: &str = ":attribute does not match the required JSON schema.";

/// Invalid Laravel settings for PHP's `JsonSchema\Validator`.
///
/// ```
/// use laravel_rust_json_schema::{ConfigError, JsonSchemaConfig};
/// let mut config = JsonSchemaConfig::default();
/// config.max_depth = 0;
/// assert!(matches!(config.validate(), Err(ConfigError::ZeroLimit("JSON_SCHEMA_MAX_DEPTH"))));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigError {
    /// An evaluation or parsing budget is zero.
    #[error("{0} must be greater than zero")]
    ZeroLimit(&'static str),
    /// The Laravel validation message is blank.
    #[error("JSON_SCHEMA_MESSAGE must contain non-whitespace text")]
    EmptyMessage,
}

/// Application settings for PHP's `JsonSchema\Validator` and `Factory` options.
///
/// ```
/// use laravel_rust_json_schema::{Draft, JsonSchemaConfig};
/// assert_eq!(JsonSchemaConfig::default().default_dialect, Draft::Draft6);
/// ```
#[derive(Debug, Clone, Section)]
#[non_exhaustive]
pub struct JsonSchemaConfig {
    /// PHP's `Factory::setDefaultDialect` fallback for strict mode.
    ///
    /// `JSON_SCHEMA_DEFAULT_DIALECT` accepts PHP's draft constraint names or canonical draft URIs.
    #[env(with = dialect_from_env, default = Draft::Draft6)]
    pub default_dialect: Draft,
    /// Enable PHP's `CHECK_MODE_STRICT`.
    #[env("JSON_SCHEMA_STRICT", default = false)]
    pub strict: bool,
    /// Enable PHP's `CHECK_MODE_DISABLE_FORMAT`.
    #[env("JSON_SCHEMA_DISABLE_FORMAT", default = false)]
    pub disable_format: bool,
    /// Enable PHP's `CHECK_MODE_VALIDATE_SCHEMA`.
    #[env("JSON_SCHEMA_VALIDATE_SCHEMA", default = false)]
    pub validate_schema: bool,
    /// Maximum nested schema or instance depth.
    #[env("JSON_SCHEMA_MAX_DEPTH", default = SecurityLimits::default().max_depth)]
    pub max_depth: usize,
    /// Maximum reference hops per evaluation path.
    #[env("JSON_SCHEMA_MAX_REF_HOPS", default = SecurityLimits::default().max_ref_hops)]
    pub max_ref_hops: usize,
    /// Maximum retained validation errors.
    #[env("JSON_SCHEMA_MAX_ERRORS", default = SecurityLimits::default().max_errors)]
    pub max_errors: usize,
    /// Maximum pattern length in bytes.
    #[env("JSON_SCHEMA_MAX_REGEX_PATTERN_BYTES", default = SecurityLimits::default().max_regex_pattern_bytes)]
    pub max_regex_pattern_bytes: usize,
    /// Maximum compiled regular expression and DFA cache size in bytes.
    #[env("JSON_SCHEMA_MAX_REGEX_COMPILED_BYTES", default = SecurityLimits::default().max_regex_compiled_bytes)]
    pub max_regex_compiled_bytes: usize,
    /// Maximum cumulative bytes copied for defaults and speculative validation.
    #[env("JSON_SCHEMA_MAX_COPIED_BYTES", default = SecurityLimits::default().max_copied_bytes)]
    pub max_copied_bytes: usize,
    /// Maximum schema evaluation steps per document.
    #[env("JSON_SCHEMA_MAX_EVALUATION_STEPS", default = SecurityLimits::default().max_evaluation_steps)]
    pub max_evaluation_steps: usize,
    /// Maximum JSON nodes visited while indexing one schema.
    #[env("JSON_SCHEMA_MAX_SCHEMA_NODES", default = SecurityLimits::default().max_schema_nodes)]
    pub max_schema_nodes: usize,
    /// Maximum bytes passed to JSON decoding by [`crate::JsonSchema::parse_json_string`].
    #[env("JSON_SCHEMA_MAX_JSON_STRING_BYTES", default = 1_048_576)]
    pub max_json_string_bytes: usize,
    /// Laravel validation message template with optional `:attribute` substitution.
    #[env("JSON_SCHEMA_MESSAGE", default = DEFAULT_VALIDATION_MESSAGE.to_owned())]
    pub message: String,
}

struct EnvDraft(Draft);

impl FromStr for EnvDraft {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Draft::from_constraint_name(value)
            .or_else(|| Draft::from_uri(value))
            .map(Self)
            .ok_or("expected a supported JSON Schema draft name or URI")
    }
}

fn dialect_from_env(env: &Env) -> Option<Draft> {
    env.get::<EnvDraft>("JSON_SCHEMA_DEFAULT_DIALECT")
        .map(|draft| draft.0)
}

impl JsonSchemaConfig {
    /// Reject zero limits and blank Laravel messages before configuring PHP's validator.
    ///
    /// ```
    /// use laravel_rust_json_schema::JsonSchemaConfig;
    /// assert!(JsonSchemaConfig::default().validate().is_ok());
    /// ```
    pub fn validate(&self) -> Result<(), ConfigError> {
        for (variable, limit) in [
            ("JSON_SCHEMA_MAX_DEPTH", self.max_depth),
            ("JSON_SCHEMA_MAX_REF_HOPS", self.max_ref_hops),
            ("JSON_SCHEMA_MAX_ERRORS", self.max_errors),
            (
                "JSON_SCHEMA_MAX_REGEX_PATTERN_BYTES",
                self.max_regex_pattern_bytes,
            ),
            (
                "JSON_SCHEMA_MAX_REGEX_COMPILED_BYTES",
                self.max_regex_compiled_bytes,
            ),
            ("JSON_SCHEMA_MAX_COPIED_BYTES", self.max_copied_bytes),
            ("JSON_SCHEMA_MAX_EVALUATION_STEPS", self.max_evaluation_steps),
            ("JSON_SCHEMA_MAX_SCHEMA_NODES", self.max_schema_nodes),
            ("JSON_SCHEMA_MAX_JSON_STRING_BYTES", self.max_json_string_bytes),
        ] {
            if limit == 0 {
                return Err(ConfigError::ZeroLimit(variable));
            }
        }
        if self.message.trim().is_empty() {
            return Err(ConfigError::EmptyMessage);
        }
        Ok(())
    }

    /// Build the Rust resource limits for PHP's `Validator` and `SchemaStorage`.
    ///
    /// ```
    /// use laravel_rust_json_schema::{JsonSchemaConfig, SecurityLimits};
    /// assert_eq!(JsonSchemaConfig::default().security_limits(), SecurityLimits::default());
    /// ```
    pub fn security_limits(&self) -> SecurityLimits {
        SecurityLimits::default()
            .with_max_depth(self.max_depth)
            .with_max_ref_hops(self.max_ref_hops)
            .with_max_errors(self.max_errors)
            .with_max_regex_pattern_bytes(self.max_regex_pattern_bytes)
            .with_max_regex_compiled_bytes(self.max_regex_compiled_bytes)
            .with_max_copied_bytes(self.max_copied_bytes)
            .with_max_evaluation_steps(self.max_evaluation_steps)
            .with_max_schema_nodes(self.max_schema_nodes)
    }

    /// Build the default `CHECK_MODE_*` flags for PHP's `Factory`.
    ///
    /// ```
    /// use laravel_rust_json_schema::{CheckMode, JsonSchemaConfig};
    /// assert_eq!(JsonSchemaConfig::default().check_mode(), CheckMode::NORMAL);
    /// ```
    pub fn check_mode(&self) -> CheckMode {
        let mut mode = CheckMode::NORMAL;
        set_flag(&mut mode, CheckMode::STRICT, Some(self.strict));
        set_flag(&mut mode, CheckMode::DISABLE_FORMAT, Some(self.disable_format));
        set_flag(&mut mode, CheckMode::VALIDATE_SCHEMA, Some(self.validate_schema));
        mode
    }
}

pub(crate) fn set_flag(mode: &mut CheckMode, flag: CheckMode, enabled: Option<bool>) {
    match enabled {
        Some(true) => mode.insert(flag),
        Some(false) => mode.remove(flag),
        None => (),
    }
}
