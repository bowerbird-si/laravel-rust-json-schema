use crate::{CheckMode, ConstraintError as C, Draft, SchemaError};
use num_bigint::BigUint;
use serde_json::{Number, Value};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::hash::{BuildHasher, Hash, Hasher, RandomState};

#[derive(PartialEq, Eq, Hash)]
struct Decimal {
    negative: bool,
    digits: String,
    power: i32,
}

impl Decimal {
    fn new(number: &Number) -> Self {
        let representation = number.as_str();
        let (negative, unsigned) = representation
            .strip_prefix('-')
            .map_or((false, representation), |n| (true, n));
        let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "0"));
        let power = exponent.parse::<i32>().unwrap_or_default();
        let (whole, fractional) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let digits = format!("{whole}{fractional}");
        let significant = digits.trim_start_matches('0').trim_end_matches('0');
        if significant.is_empty() {
            return Self {
                negative: false,
                digits: String::new(),
                power: 0,
            };
        }
        let trailing = digits.len() - digits.trim_end_matches('0').len();
        Self {
            negative,
            digits: significant.into(),
            power: power - fractional.len() as i32 + trailing as i32,
        }
    }

    fn cmp(&self, other: &Self) -> Ordering {
        if self.digits.is_empty() || other.digits.is_empty() {
            let sign = |number: &Self| {
                if number.digits.is_empty() {
                    0
                } else if number.negative {
                    -1
                } else {
                    1
                }
            };
            return sign(self).cmp(&sign(other));
        }
        if self.negative != other.negative {
            return other.negative.cmp(&self.negative);
        }
        let magnitude = |n: &Self| n.power + n.digits.len() as i32;
        let order = magnitude(self)
            .cmp(&magnitude(other))
            .then_with(|| self.digits.cmp(&other.digits));
        if self.negative { order.reverse() } else { order }
    }

    fn divides(&self, dividend: &Self) -> bool {
        if self.digits.is_empty() || self.negative {
            return false;
        }
        if dividend.digits.is_empty() {
            return true;
        }
        let Ok(power) = u32::try_from(dividend.power - self.power) else {
            return false;
        };
        if let Ok(divisor) = self.digits.parse::<u64>() {
            return small_divides(&dividend.digits, divisor, u64::from(power));
        }
        let Some(divisor) = BigUint::parse_bytes(self.digits.as_bytes(), 10) else {
            return false;
        };
        let Some(dividend) = BigUint::parse_bytes(dividend.digits.as_bytes(), 10) else {
            return false;
        };
        // Reducing the exponentiation modulo the divisor avoids materializing powers of ten.
        let factor = BigUint::from(10u8).modpow(&BigUint::from(power), &divisor);
        ((dividend % &divisor) * factor) % divisor == BigUint::ZERO
    }
}

fn small_divides(digits: &str, divisor: u64, mut power: u64) -> bool {
    let divisor = u128::from(divisor);
    let mut remainder = digits
        .bytes()
        .fold(0, |acc, digit| (acc * 10 + u128::from(digit - b'0')) % divisor);
    let mut factor = 10 % divisor;
    while power != 0 {
        if power & 1 == 1 {
            remainder = remainder * factor % divisor;
        }
        factor = factor * factor % divisor;
        power >>= 1;
    }
    remainder == 0
}

pub(crate) fn compare(left: &Number, right: &Number) -> Ordering {
    Decimal::new(left).cmp(&Decimal::new(right))
}

pub(crate) fn multiple_of(
    number: &Number,
    divisor: &Number,
    charge: impl FnOnce(usize) -> Result<(), SchemaError>,
) -> Result<bool, SchemaError> {
    let dividend = Decimal::new(number);
    let divisor = Decimal::new(divisor);
    let power = u32::try_from(dividend.power - divisor.power).unwrap_or_default();
    let exponent_steps = (u32::BITS - power.leading_zeros()) as usize;
    let limbs = divisor.digits.len().div_ceil(9).max(1);
    // Charge coefficient parsing and the modular squarings/multiplications before doing them.
    charge(dividend.digits.len().div_ceil(16) + (exponent_steps + 1) * limbs * limbs)?;
    Ok(divisor.divides(&dividend))
}

/// Check operands before decimal normalization or integer arithmetic.
pub(crate) fn check_number(text: &str) -> Result<(), SchemaError> {
    let limit = SchemaError::LimitExceeded("numeric_precision");
    // A sign, decimal point, exponent marker/sign, and up to five exponent digits.
    if text.len() > 1_033 {
        return Err(limit);
    }
    let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    if mantissa.bytes().filter(u8::is_ascii_digit).count() > 1_024
        || exponent.trim_start_matches(['+', '-']).len() > 5
        || exponent
            .parse::<i32>()
            .map_or(true, |exp| exp.unsigned_abs() > 10_000)
    {
        return Err(limit);
    }
    Ok(())
}

pub(crate) fn numeric_string(text: &str) -> Result<Option<Number>, SchemaError> {
    let text = text.trim();
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let exponent_start = unsigned.find(['e', 'E']).unwrap_or(unsigned.len());
    let (mantissa, exponent) = unsigned.split_at(exponent_start);
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if (whole.is_empty() && fraction.is_empty())
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return Ok(None);
    }
    if !exponent.is_empty() {
        let digits = exponent[1..].strip_prefix(['+', '-']).unwrap_or(&exponent[1..]);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(None);
        }
    }
    check_number(text)?;
    let whole = whole.trim_start_matches('0');
    let sign = if text.starts_with('-') { "-" } else { "" };
    let whole = if whole.is_empty() { "0" } else { whole };
    let fraction = if fraction.is_empty() {
        String::new()
    } else {
        format!(".{fraction}")
    };
    Ok(format!("{sign}{whole}{fraction}{exponent}").parse().ok())
}

pub(crate) fn matches_type(
    value: &Value,
    kind: &str,
    draft: Draft,
    mode: CheckMode,
) -> Result<bool, SchemaError> {
    let strict = mode.contains(CheckMode::STRICT);
    Ok(match kind {
        "any" if !strict || draft == Draft::Draft3 => true,
        "object" => {
            value.is_object()
                || (mode.contains(CheckMode::TYPE_CAST) && value.as_array().is_some_and(Vec::is_empty))
        }
        "array" => value.is_array(),
        "integer" => value.as_number().is_some_and(|number| {
            if strict && draft >= Draft::Draft6 {
                Decimal::new(number).power >= 0
            } else if strict {
                !number.as_str().contains(['.', 'e', 'E'])
            } else {
                number.is_i64()
            }
        }),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        "null" => value.is_null(),
        other => {
            return Err(SchemaError::InvalidArgument(format!(
                "unknown JSON type {other:?}"
            )));
        }
    })
}

pub(crate) fn coerce(value: &Value, kind: &str) -> Result<Option<Value>, SchemaError> {
    let mut scalar = value;
    if matches!(kind, "boolean" | "number" | "integer" | "string" | "null") {
        while let Some([item]) = scalar.as_array().map(Vec::as_slice) {
            scalar = item;
        }
    }
    Ok(match (kind, scalar) {
        ("array", v) if !v.is_object() && !v.is_array() => Some(Value::Array(vec![v.clone()])),
        ("boolean", Value::String(s)) => match s.as_str() {
            "1" | "true" => Some(Value::Bool(true)),
            "0" | "false" => Some(Value::Bool(false)),
            _ => None,
        },
        ("boolean", Value::Number(n)) if n.as_i64() == Some(1) => Some(Value::Bool(true)),
        ("boolean", Value::Number(n)) if n.as_i64() == Some(0) => Some(Value::Bool(false)),
        ("boolean", Value::Bool(b)) => Some(Value::Bool(*b)),
        ("boolean", Value::Null) => Some(Value::Bool(false)),
        ("number" | "integer", v) => {
            let number = match v {
                Value::Number(n) => n.clone(),
                Value::Bool(b) => Number::from(i64::from(*b)),
                Value::Null => Number::from(0),
                Value::String(s) => {
                    let Some(number) = numeric_string(s)? else {
                        return Ok(None);
                    };
                    number
                }
                _ => return Ok(None),
            };
            let number = if kind == "integer" && !number.is_i64() {
                normalize_integer(number)
            } else {
                number
            };
            Some(Value::Number(number))
        }
        ("string", Value::String(s)) => Some(Value::String(s.clone())),
        ("string", Value::Number(n)) => Some(Value::String(n.to_string())),
        ("string", Value::Bool(b)) => Some(Value::String(b.to_string())),
        ("string" | "null", Value::Null) => Some(if kind == "null" {
            Value::Null
        } else {
            Value::String(String::new())
        }),
        ("null", Value::String(s)) if s.is_empty() => Some(Value::Null),
        ("null", Value::Number(n)) if n.as_i64() == Some(0) => Some(Value::Null),
        ("null", Value::Bool(false)) => Some(Value::Null),
        _ => None,
    })
}

fn normalize_integer(number: Number) -> Number {
    let decimal = Decimal::new(&number);
    let Ok(power) = usize::try_from(decimal.power) else {
        return number;
    };
    if power > 19 || decimal.digits.len() + power > 19 {
        return number;
    }
    if decimal.digits.is_empty() {
        return Number::from(0);
    }
    let sign = if decimal.negative { "-" } else { "" };
    format!("{sign}{}{}", decimal.digits, "0".repeat(power))
        .parse::<i64>()
        .map_or(number, Number::from)
}

pub(crate) fn equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => Decimal::new(a) == Decimal::new(b),
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal(a, b)),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| equal(value, other)))
        }
        _ => left == right,
    }
}

pub(crate) fn unique(
    items: &[Value],
    mut charge: impl FnMut(&Value) -> Result<(), SchemaError>,
) -> Result<bool, SchemaError> {
    let mut seen = HashSet::new();
    let build_hasher = RandomState::new();
    for item in items {
        charge(item)?;
        if !seen.insert(Canonical(item, &build_hasher)) {
            return Ok(false);
        }
    }
    Ok(true)
}

struct Canonical<'a>(&'a Value, &'a RandomState);

impl PartialEq for Canonical<'_> {
    fn eq(&self, other: &Self) -> bool {
        equal(self.0, other.0)
    }
}

impl Eq for Canonical<'_> {}

impl Hash for Canonical<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self.0).hash(state);
        match self.0 {
            Value::Null => {}
            Value::Bool(value) => value.hash(state),
            Value::Number(value) => Decimal::new(value).hash(state),
            Value::String(value) => value.hash(state),
            Value::Array(values) => {
                values.len().hash(state);
                for value in values {
                    Self(value, self.1).hash(state);
                }
            }
            Value::Object(values) => {
                values.len().hash(state);
                // Use a keyed, order-independent combination because JSON object order is immaterial.
                let mut sum = 0u64;
                let mut xor = 0u64;
                for (key, value) in values {
                    let hash = self.1.hash_one((key, Self(value, self.1)));
                    sum = sum.wrapping_add(hash);
                    xor ^= hash;
                }
                (sum, xor).hash(state);
            }
        }
    }
}

pub(crate) fn size_errors(
    schema: &Value,
    size: usize,
    minimum: (&str, C),
    maximum: (&str, C),
) -> [Option<C>; 2] {
    let size = Number::from(size as u64);
    [
        schema
            .get(minimum.0)
            .and_then(Value::as_number)
            .filter(|min| compare(&size, min).is_lt())
            .map(|_| minimum.1),
        schema
            .get(maximum.0)
            .and_then(Value::as_number)
            .filter(|max| compare(&size, max).is_gt())
            .map(|_| maximum.1),
    ]
}
