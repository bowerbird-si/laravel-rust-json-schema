use crate::SchemaError;
use std::fmt;

/// A resource name and JSON Pointer, corresponding to PHP's `Entity\JsonPointer`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JsonPointer {
    filename: String,
    paths: Vec<String>,
}

impl JsonPointer {
    /// Parses a raw RFC 6901 pointer, a fragment pointer, or a resource URI with a fragment pointer.
    ///
    /// ```
    /// # use laravel_rust_json_schema_core::JsonPointer;
    /// let pointer = JsonPointer::parse("#/a~1b")?;
    /// assert_eq!(pointer.property_paths(), &["a/b"]);
    /// # Ok::<(), laravel_rust_json_schema_core::SchemaError>(())
    /// ```
    pub fn parse(input: &str) -> Result<Self, SchemaError> {
        let (filename, raw, fragment) = if let Some((filename, fragment)) = input.split_once('#') {
            (filename, fragment, true)
        } else if input.starts_with('/') {
            ("", input, false)
        } else {
            (input, "", false)
        };
        let decoded;
        let raw = if fragment {
            decoded = percent_decode(raw).ok_or_else(|| SchemaError::UnresolvablePointer(input.into()))?;
            decoded.as_str()
        } else {
            raw
        };
        let paths = if raw.is_empty() {
            Vec::new()
        } else {
            raw.strip_prefix('/')
                .ok_or_else(|| SchemaError::UnresolvablePointer(input.into()))?
                .split('/')
                .map(|token| {
                    Self::unescape(token).ok_or_else(|| SchemaError::UnresolvablePointer(input.into()))
                })
                .collect::<Result<_, _>>()?
        };
        Ok(Self {
            filename: filename.into(),
            paths,
        })
    }

    /// Returns the resource part, like PHP's `getFilename`.
    pub fn filename(&self) -> &str {
        &self.filename
    }

    /// Returns decoded segments, like PHP's `getPropertyPaths`.
    pub fn property_paths(&self) -> &[String] {
        &self.paths
    }

    /// Decodes RFC 6901 token escapes, like PHP's `decodePath`.
    pub fn unescape(segment: &str) -> Option<String> {
        let mut result = String::new();
        let mut chars = segment.chars();
        while let Some(c) = chars.next() {
            result.push(if c == '~' {
                match chars.next()? {
                    '0' => '~',
                    '1' => '/',
                    _ => return None,
                }
            } else {
                c
            });
        }
        Some(result)
    }

    /// Encodes an RFC 6901 token using the escapes in PHP's `encodePath`.
    pub fn encode(segment: &str) -> String {
        segment.replace('~', "~0").replace('/', "~1")
    }

    /// Returns a copy with one segment appended, like PHP's `withAppendedPath`.
    #[must_use]
    pub fn with_appended_path(&self, path: impl ToString) -> Self {
        let mut pointer = self.clone();
        let path = path.to_string();
        if !path.is_empty() {
            pointer.paths.push(path);
        }
        pointer
    }

    /// Returns the encoded fragment, like PHP's `getPropertyPathAsString`.
    pub fn property_path_string(&self) -> String {
        let mut result = String::from("#");
        for byte in self.as_pointer_string().bytes() {
            if crate::uri::is_pchar(byte) || matches!(byte, b'/' | b'?') {
                result.push(char::from(byte));
            } else {
                use std::fmt::Write as _;
                let _ = write!(result, "%{byte:02X}");
            }
        }
        result
    }

    /// Returns the RFC 6901 pointer without a fragment marker.
    pub fn as_pointer_string(&self) -> String {
        self.paths.iter().fold(String::new(), |mut pointer, segment| {
            pointer.push('/');
            pointer.push_str(&Self::encode(segment));
            pointer
        })
    }

    /// Returns the dotted property path used by PHP's `Validator::getErrors`.
    pub fn to_property_path(&self) -> String {
        self.paths.iter().fold(String::new(), |mut property, key| {
            append_property(&mut property, key);
            property
        })
    }
}

impl fmt::Display for JsonPointer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}{}", self.filename, self.property_path_string())
    }
}

pub(crate) fn append_property(property: &mut String, key: &str) {
    if !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_digit()) {
        property.push('[');
        property.push_str(key);
        property.push(']');
    } else {
        if !property.is_empty() {
            property.push('.');
        }
        property.push_str(key);
    }
}

pub(crate) fn percent_decode(value: &str) -> Option<String> {
    let mut decoded = Vec::with_capacity(value.len());
    let mut bytes = value.bytes();
    while let Some(byte) = bytes.next() {
        let byte = if byte == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)?;
            let low = char::from(bytes.next()?).to_digit(16)?;
            (high * 16 + low) as u8
        } else {
            byte
        };
        decoded.push(byte);
    }
    String::from_utf8(decoded).ok()
}
