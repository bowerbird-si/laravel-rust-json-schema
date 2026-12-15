use std::fmt;
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, BitXor, BitXorAssign, Not};

/// The JSON Schema dialect, corresponding to PHP's `DraftIdentifiers`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Draft {
    /// PHP's `DRAFT_3`.
    Draft3,
    /// PHP's `DRAFT_4`.
    Draft4,
    /// PHP's `DRAFT_6`, the default strict dialect.
    #[default]
    Draft6,
    /// PHP's `DRAFT_7`.
    Draft7,
    /// PHP's `DRAFT_2019_09`.
    Draft2019_09,
}

impl Draft {
    /// Looks up a PHP `DraftIdentifiers` URI, with an optional empty fragment.
    ///
    /// ```
    /// # use laravel_rust_json_schema_core::Draft;
    /// assert_eq!(Draft::from_uri("http://json-schema.org/draft-07/schema"), Some(Draft::Draft7));
    /// ```
    pub fn from_uri(uri: &str) -> Option<Self> {
        let uri = uri.strip_suffix('#').unwrap_or(uri);
        let (_, path) = uri.split_once("://")?;
        if !uri.starts_with("https://") && !uri.starts_with("http://") {
            return None;
        }
        match path {
            "json-schema.org/draft-03/schema" => Some(Self::Draft3),
            "json-schema.org/draft-04/schema" => Some(Self::Draft4),
            "json-schema.org/draft-06/schema" => Some(Self::Draft6),
            "json-schema.org/draft-07/schema" => Some(Self::Draft7),
            "json-schema.org/draft/2019-09/schema" => Some(Self::Draft2019_09),
            _ => None,
        }
    }

    /// Returns the canonical URI, like PHP's `DraftIdentifiers::getValue`.
    pub const fn to_uri(self) -> &'static str {
        match self {
            Self::Draft3 => "http://json-schema.org/draft-03/schema#",
            Self::Draft4 => "http://json-schema.org/draft-04/schema#",
            Self::Draft6 => "http://json-schema.org/draft-06/schema#",
            Self::Draft7 => "http://json-schema.org/draft-07/schema#",
            Self::Draft2019_09 => "https://json-schema.org/draft/2019-09/schema",
        }
    }

    /// Returns the URI without its fragment, like PHP's `withoutFragment`.
    pub fn without_fragment(self) -> &'static str {
        self.to_uri().trim_end_matches('#')
    }

    /// Looks up a draft from PHP's `fromConstraintName` names.
    pub fn from_constraint_name(name: &str) -> Option<Self> {
        match name {
            "draft3" | "draft03" => Some(Self::Draft3),
            "draft4" | "draft04" => Some(Self::Draft4),
            "draft6" | "draft06" => Some(Self::Draft6),
            "draft7" | "draft07" => Some(Self::Draft7),
            "draft2019-09" => Some(Self::Draft2019_09),
            _ => None,
        }
    }
}

macro_rules! flags {
    ($(#[$meta:meta])* $name:ident($bits:ty) { $($(#[$doc:meta])* $flag:ident = $value:expr;)* }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub struct $name($bits);

        impl $name {
            $($(#[$doc])* pub const $flag: Self = Self($value);)*

            /// Constructs an empty mask.
            pub const fn empty() -> Self { Self(0) }
            /// Constructs a mask from PHP's integer representation, preserving unknown bits.
            pub const fn from_bits_retain(bits: $bits) -> Self { Self(bits) }
            /// Returns the PHP integer representation.
            pub const fn bits(self) -> $bits { self.0 }
            /// Tests whether this mask contains every bit in the given mask.
            pub const fn contains(self, other: Self) -> bool { self.0 & other.0 == other.0 }
            /// Tests whether the masks share at least one bit.
            pub const fn intersects(self, other: Self) -> bool { self.0 & other.0 != 0 }
            /// Combines the bits of both masks.
            pub const fn union(self, other: Self) -> Self { Self(self.0 | other.0) }
            /// Returns the bits common to both masks.
            pub const fn intersection(self, other: Self) -> Self { Self(self.0 & other.0) }
            /// Returns the bits of this mask absent from the other mask.
            pub const fn difference(self, other: Self) -> Self { Self(self.0 & !other.0) }
            /// Tests whether the mask has zero bits set.
            pub const fn is_empty(self) -> bool { self.0 == 0 }
            /// Sets the given bits, like PHP's `Factory::addConfig`.
            pub fn insert(&mut self, other: Self) { *self = self.union(other); }
            /// Clears the given bits, like PHP's `Factory::removeConfig`.
            pub fn remove(&mut self, other: Self) { *self = self.difference(other); }
        }
        impl BitOr for $name { type Output = Self; fn bitor(self, rhs: Self) -> Self { self.union(rhs) } }
        impl BitAnd for $name { type Output = Self; fn bitand(self, rhs: Self) -> Self { self.intersection(rhs) } }
        impl BitXor for $name { type Output = Self; fn bitxor(self, rhs: Self) -> Self { Self(self.0 ^ rhs.0) } }
        impl BitOrAssign for $name { fn bitor_assign(&mut self, rhs: Self) { self.insert(rhs); } }
        impl BitAndAssign for $name { fn bitand_assign(&mut self, rhs: Self) { *self = *self & rhs; } }
        impl BitXorAssign for $name { fn bitxor_assign(&mut self, rhs: Self) { *self = *self ^ rhs; } }
        impl Not for $name { type Output = Self; fn not(self) -> Self { Self(!self.0) } }
    };
}

flags! {
    /// Validation flags corresponding to PHP's `Constraint::CHECK_MODE_*` constants.
    CheckMode(u32) {
        /// PHP's `CHECK_MODE_NORMAL` enables compatibility validation.
        NORMAL = 1;
        /// PHP's `CHECK_MODE_TYPE_CAST` accepts an empty array as an object.
        TYPE_CAST = 2;
        /// PHP's `CHECK_MODE_COERCE_TYPES` converts supported values in place.
        COERCE_TYPES = 4;
        /// PHP's `CHECK_MODE_APPLY_DEFAULTS` inserts missing values.
        APPLY_DEFAULTS = 8;
        /// PHP's `CHECK_MODE_EXCEPTIONS` reports a validation error as a typed failure.
        EXCEPTIONS = 16;
        /// PHP's `CHECK_MODE_DISABLE_FORMAT` skips format checks.
        DISABLE_FORMAT = 32;
        /// PHP's `CHECK_MODE_EARLY_COERCE` tries conversion in type declaration order.
        EARLY_COERCE = 64;
        /// PHP's `CHECK_MODE_ONLY_REQUIRED_DEFAULTS` inserts defaults for required values only.
        ONLY_REQUIRED_DEFAULTS = 128;
        /// PHP's `CHECK_MODE_VALIDATE_SCHEMA` checks the schema against its meta-schema.
        VALIDATE_SCHEMA = 256;
        /// PHP's `CHECK_MODE_STRICT` dispatches by the declared or configured dialect.
        STRICT = 512;
    }
}

impl Default for CheckMode {
    fn default() -> Self {
        Self::NORMAL
    }
}

flags! {
    /// Error context mask, corresponding to PHP's `Validator::ERROR_*` constants.
    ErrorContext(i32) {
        /// PHP's `ERROR_NONE`.
        NONE = 0;
        /// PHP's `ERROR_DOCUMENT_VALIDATION`.
        DOCUMENT_VALIDATION = 1;
        /// PHP's `ERROR_SCHEMA_VALIDATION`.
        SCHEMA_VALIDATION = 2;
        /// PHP's `ERROR_ALL`.
        ALL = -1;
    }
}

impl Default for ErrorContext {
    fn default() -> Self {
        Self::NONE
    }
}

macro_rules! constraints {
    ($($name:ident => $value:literal),* $(,)?) => {
        /// The failing assertion, corresponding to PHP's `ConstraintError`.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum ConstraintError {
            $(#[doc = concat!("PHP's `ConstraintError` value `", $value, "`.")] $name,)*
        }
        impl ConstraintError {
            /// Returns the exact value from PHP's `ConstraintError::getValue`.
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$name => $value,)* }
            }
        }
    };
}

constraints! {
    AdditionalItems => "additionalItems", AdditionalProp => "additionalProp",
    AllOf => "allOf", AnyOf => "anyOf", Dependencies => "dependencies",
    Disallow => "disallow", DivisibleBy => "divisibleBy", Enum => "enum", Const => "const",
    Contains => "contains", ExclusiveMinimum => "exclusiveMinimum", ExclusiveMaximum => "exclusiveMaximum",
    False => "false", ColorFormat => "colorFormat", DateFormat => "dateFormat",
    DateTimeFormat => "dateTimeFormat", DateUtcFormat => "dateUtcFormat", DurationFormat => "durationFormat",
    EmailFormat => "emailFormat", StyleHostName => "styleHostName", IpFormat => "ipFormat",
    JsonPointerFormat => "jsonPointerFormat", PhoneFormat => "phoneFormat", RegexFormat => "regexFormat",
    RelativeJsonPointerFormat => "relativeJsonPointerFormat", StyleFormat => "styleFormat",
    TimeFormat => "timeFormat", UriTemplateFormat => "uriTemplateFormat", UrlFormat => "urlFormat",
    UrlRefFormat => "urlRefFormat", UuidFormat => "uuidFormat", InvalidSchema => "invalidSchema",
    MaxLength => "maxLength", MinLength => "minLength", MaxContains => "maxContains",
    Maximum => "maximum", MinContains => "minContains", MinItems => "minItems",
    Minimum => "minimum", MissingMaximum => "missingMaximum", MissingMinimum => "missingMinimum",
    MaxItems => "maxItems", MultipleOf => "multipleOf", Not => "not", OneOf => "oneOf",
    Required => "required", Requires => "requires", Pattern => "pattern", Pregrex => "pregrex",
    MinProperties => "minProperties", MaxProperties => "maxProperties", PropertyNames => "propertyNames",
    Type => "type", UniqueItems => "uniqueItems", UnevaluatedItems => "unevaluatedItems",
    UnevaluatedProperties => "unevaluatedProperties", ContentMediaType => "contentMediaType",
    ContentEncoding => "contentEncoding",
}

/// One error record from PHP's `Validator::getErrors`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ValidationError {
    /// PHP's dot-and-bracket path, for example `items[0].name`.
    pub property: String,
    /// The PHP error pointer, for example `/items/0/name`. Percent signs are escaped as `%25`.
    pub pointer: String,
    /// A human-readable description of the assertion failure.
    pub message: String,
    /// PHP's `ConstraintError` identifier.
    pub constraint: ConstraintError,
    /// PHP's validation error context.
    pub context: ErrorContext,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.pointer.is_empty() {
            formatter.write_str(&self.message)
        } else {
            write!(formatter, "{}: {}", self.pointer, self.message)
        }
    }
}

/// Operational failures corresponding to exceptions from PHP's `Validator` and `SchemaStorage`.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SchemaError {
    /// PHP's `InvalidArgumentException`.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    /// PHP's `InvalidSchemaException`.
    #[error("invalid schema: {0}")]
    InvalidSchema(String),
    /// PHP's `UnresolvableJsonPointerException`.
    #[error("unresolvable JSON pointer: {0}")]
    UnresolvablePointer(String),
    /// A reference re-entered the same schema at the same instance location.
    #[error("cyclic schema reference: {0}")]
    CyclicReference(String),
    /// A requested resource could not be found.
    #[error("schema resource not found: {0}")]
    ResourceNotFound(String),
    /// An external resource was requested without a configured retriever.
    #[error("external schema retrieval is disabled: {0}")]
    RemoteRetrievalDisabled(String),
    /// PHP's `UriResolver` could not parse or resolve a URI.
    #[error("invalid URI reference: {0}")]
    UriResolution(String),
    /// The safe regex engine rejected a schema pattern.
    #[error("invalid regular expression: {0}")]
    InvalidRegex(String),
    /// A configured resource limit was exceeded.
    #[error("security limit exceeded: {0}")]
    LimitExceeded(&'static str),
    /// PHP's `ValidationException` under `CHECK_MODE_EXCEPTIONS`.
    #[error("{0}")]
    ValidationFailed(ValidationError),
}

/// Per-operation resource limits for validation and schema indexing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SecurityLimits {
    /// Maximum nested schema or instance depth.
    pub max_depth: usize,
    /// Maximum reference hops along an evaluation path.
    pub max_ref_hops: usize,
    /// Maximum number of retained validation errors before returning an error.
    pub max_errors: usize,
    /// Maximum input pattern length in bytes.
    pub max_regex_pattern_bytes: usize,
    /// Maximum compiled regex size and DFA cache size in bytes.
    pub max_regex_compiled_bytes: usize,
    /// Maximum regex compilations per validation, including format syntax checks.
    pub max_regex_compilations: usize,
    /// Maximum cumulative bytes copied for defaults and speculative validation.
    pub max_copied_bytes: usize,
    /// Maximum schema evaluations and inner-loop work per validation, including failed branches.
    pub max_evaluation_steps: usize,
    /// Maximum number of JSON nodes inspected when indexing one schema document.
    pub max_schema_nodes: usize,
}

impl Default for SecurityLimits {
    fn default() -> Self {
        Self {
            max_depth: 64,
            max_ref_hops: 64,
            max_errors: 1_000,
            max_regex_pattern_bytes: 16_384,
            max_regex_compiled_bytes: 262_144,
            max_regex_compilations: 128,
            max_copied_bytes: 1_048_576,
            max_evaluation_steps: 100_000,
            max_schema_nodes: 50_000,
        }
    }
}

macro_rules! limit_builder {
    ($($method:ident => $field:ident),* $(,)?) => {
        impl SecurityLimits {
            $(#[doc = concat!("Returns limits with `", stringify!($field), "` set to the supplied value.")]
            #[must_use]
            pub const fn $method(mut self, value: usize) -> Self {
                self.$field = value;
                self
            })*
        }
    };
}
limit_builder! {
    with_max_depth => max_depth,
    with_max_ref_hops => max_ref_hops,
    with_max_errors => max_errors,
    with_max_regex_pattern_bytes => max_regex_pattern_bytes,
    with_max_regex_compiled_bytes => max_regex_compiled_bytes,
    with_max_regex_compilations => max_regex_compilations,
    with_max_copied_bytes => max_copied_bytes,
    with_max_evaluation_steps => max_evaluation_steps,
    with_max_schema_nodes => max_schema_nodes,
}
