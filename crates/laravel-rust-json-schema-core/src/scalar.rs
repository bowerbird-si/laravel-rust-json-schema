use crate::{CheckMode, ConstraintError as C, Draft, SchemaError};
use num_bigint::{BigInt, BigUint, Sign};
use serde_json::{Number, Value};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::hash::{BuildHasher, Hash, Hasher, RandomState};

#[derive(PartialEq, Eq, Hash)]
struct Decimal {
    negative: bool,
    digits: String,
    power: BigInt,
}

impl Decimal {
    fn new(number: &Number) -> Self {
        let representation = number.to_string();
        let (negative, unsigned) = representation
            .strip_prefix('-')
            .map_or((false, representation.as_str()), |n| (true, n));
        let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "0"));
        let power = exponent.parse::<BigInt>().unwrap_or_default();
        let (whole, fractional) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let digits = format!("{whole}{fractional}");
        let significant = digits.trim_start_matches('0').trim_end_matches('0');
        if significant.is_empty() {
            return Self {
                negative: false,
                digits: String::new(),
                power: BigInt::ZERO,
            };
        }
        let trailing = digits.len() - digits.trim_end_matches('0').len();
        Self {
            negative,
            digits: significant.into(),
            power: power - fractional.len() + trailing,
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
        let magnitude = |n: &Self| &n.power + n.digits.len();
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
        let Some(power) = (&dividend.power - &self.power).to_biguint() else {
            return false;
        };
        if let (Ok(divisor), Ok(power)) = (self.digits.parse::<u64>(), u64::try_from(&power)) {
            return small_divides(&dividend.digits, divisor, power);
        }
        let Some(divisor) = BigUint::parse_bytes(self.digits.as_bytes(), 10) else {
            return false;
        };
        let Some(dividend) = BigUint::parse_bytes(dividend.digits.as_bytes(), 10) else {
            return false;
        };
        // Reducing the exponentiation modulo the divisor avoids materializing powers of ten.
        let factor = BigUint::from(10u8).modpow(&power, &divisor);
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

pub(crate) fn multiple_of(number: &Number, divisor: &Number) -> bool {
    Decimal::new(divisor).divides(&Decimal::new(number))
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
                Decimal::new(number).power.sign() != Sign::Minus
            } else {
                if strict {
                    !number.to_string().contains(['.', 'e', 'E'])
                } else {
                    number.is_i64()
                }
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

pub(crate) fn coerce(value: &Value, kind: &str) -> Option<Value> {
    let mut scalar = value;
    if matches!(kind, "boolean" | "number" | "integer" | "string" | "null") {
        while let Some([item]) = scalar.as_array().map(Vec::as_slice) {
            scalar = item;
        }
    }
    match (kind, scalar) {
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
                    let s = s.trim();
                    if let Ok(n) = s.parse::<i64>() {
                        return Some(Value::from(n));
                    }
                    Number::from_f64(s.parse().ok()?)?
                }
                _ => return None,
            };
            if kind == "number" || number.is_i64() {
                Some(Value::Number(number))
            } else {
                let abs = Decimal::new(&number);
                let power = usize::try_from(&abs.power).ok()?;
                if power > 19 || abs.digits.len() + power > 19 {
                    return None;
                }
                if abs.digits.is_empty() {
                    return Some(Value::from(0));
                }
                let s = format!(
                    "{}{}{}",
                    if abs.negative { "-" } else { "" },
                    abs.digits,
                    "0".repeat(power)
                );
                Some(Value::from(s.parse::<i64>().ok()?))
            }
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
    }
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

pub(crate) fn unique(items: &[Value]) -> bool {
    let mut seen = HashSet::with_capacity(items.len());
    let build_hasher = RandomState::new();
    items
        .iter()
        .all(|item| seen.insert(Canonical(item, &build_hasher)))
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
