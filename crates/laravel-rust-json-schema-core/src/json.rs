use crate::SchemaError;
use serde_json::{Map, Value};

/// Decode JSON while preserving its wire types, as PHP's `json_decode` does.
/// The root is at depth zero. The parser also has a hard nesting ceiling of 128.
///
/// ```
/// use laravel_rust_json_schema_core::parse_json_bounded;
/// assert!(parse_json_bounded(r#"{"$serde_json::private::Number":"123"}"#, 64)?.is_object());
/// # Ok::<(), laravel_rust_json_schema_core::SchemaError>(())
/// ```
pub fn parse_json_bounded(input: &str, max_depth: usize) -> Result<Value, SchemaError> {
    let mut parser = Parser {
        input,
        max_depth: max_depth.min(128),
    };
    let value = parser.value(0)?;
    if parser.trim().is_empty() {
        Ok(value)
    } else {
        Err(invalid())
    }
}

struct Parser<'a> {
    input: &'a str,
    max_depth: usize,
}

fn invalid() -> SchemaError {
    SchemaError::InvalidArgument("invalid JSON text".into())
}

impl<'a> Parser<'a> {
    fn trim(&mut self) -> &'a str {
        self.input = self.input.trim_start_matches([' ', '\n', '\r', '\t']);
        self.input
    }

    fn take(&mut self, token: &str) -> bool {
        if let Some(rest) = self.trim().strip_prefix(token) {
            self.input = rest;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, token: &str) -> Result<(), SchemaError> {
        if self.take(token) { Ok(()) } else { Err(invalid()) }
    }

    fn string(&mut self) -> Result<String, SchemaError> {
        let input = self.trim();
        let body = input.strip_prefix('"').ok_or_else(invalid)?;
        let mut escaped = false;
        for (index, byte) in body.bytes().enumerate() {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                let end = index + 2;
                let parsed = serde_json::from_str(&input[..end]).map_err(|_| invalid())?;
                self.input = &input[end..];
                return Ok(parsed);
            }
        }
        Err(invalid())
    }

    fn number(&mut self) -> Result<Value, SchemaError> {
        fn digits(bytes: &[u8], position: &mut usize) -> Result<(), SchemaError> {
            let count = bytes[*position..]
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            if count == 0 {
                return Err(invalid());
            }
            *position += count;
            Ok(())
        }

        let bytes = self.input.as_bytes();
        let mut end = usize::from(bytes.first() == Some(&b'-'));
        if bytes.get(end) == Some(&b'0') {
            end += 1;
        } else {
            digits(bytes, &mut end)?;
        }
        if bytes.get(end) == Some(&b'.') {
            end += 1;
            digits(bytes, &mut end)?;
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            end += 1;
            end += usize::from(matches!(bytes.get(end), Some(b'+' | b'-')));
            digits(bytes, &mut end)?;
        }
        let number = self.input[..end].parse().map_err(|_| invalid())?;
        self.input = &self.input[end..];
        Ok(Value::Number(number))
    }

    fn value(&mut self, depth: usize) -> Result<Value, SchemaError> {
        if depth > self.max_depth {
            return Err(SchemaError::LimitExceeded("max_depth"));
        }
        match self.trim().as_bytes().first() {
            Some(b'{') => {
                self.expect("{")?;
                let mut entries = Map::new();
                if !self.take("}") {
                    loop {
                        let key = self.string()?;
                        self.expect(":")?;
                        entries.insert(key, self.value(depth + 1)?);
                        if self.take("}") {
                            break;
                        }
                        self.expect(",")?;
                    }
                }
                Ok(Value::Object(entries))
            }
            Some(b'[') => {
                self.expect("[")?;
                let mut items = Vec::new();
                if !self.take("]") {
                    loop {
                        items.push(self.value(depth + 1)?);
                        if self.take("]") {
                            break;
                        }
                        self.expect(",")?;
                    }
                }
                Ok(Value::Array(items))
            }
            Some(b'"') => self.string().map(Value::String),
            Some(b't') => self.expect("true").map(|()| Value::Bool(true)),
            Some(b'f') => self.expect("false").map(|()| Value::Bool(false)),
            Some(b'n') => self.expect("null").map(|()| Value::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(invalid()),
        }
    }
}
