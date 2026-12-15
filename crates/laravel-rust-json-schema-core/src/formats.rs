use crate::{ConstraintError as C, Draft, JsonPointer, SchemaError, SecurityLimits, uri};
use regex::{Regex, RegexBuilder};
use serde_json::Value;
use std::collections::HashSet;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::LazyLock;

pub(crate) fn compile(pattern: &str, limits: SecurityLimits) -> Result<Regex, SchemaError> {
    compile_ecma(pattern, limits, false)
}

// Syntax-only checks can recognize constructs that the execution engine deliberately excludes.
fn compile_ecma(pattern: &str, limits: SecurityLimits, syntax_only: bool) -> Result<Regex, SchemaError> {
    if pattern.len() > limits.max_regex_pattern_bytes {
        return Err(SchemaError::LimitExceeded("max_regex_pattern_bytes"));
    }
    let mut translated = String::new();
    let mut input = pattern;
    let mut class = false;
    let mut references = HashSet::new();
    let mut numeric_references = HashSet::new();
    while let Some(c) = input.chars().next() {
        input = &input[c.len_utf8()..];
        match c {
            '\\' => {
                let Some(escape) = input.chars().next() else {
                    return Err(SchemaError::InvalidRegex("trailing escape".into()));
                };
                input = &input[escape.len_utf8()..];
                let space = r"\x09-\x0D\x20\xA0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000\uFEFF";
                match escape {
                    'd' => translated.push_str("[0-9]"),
                    'D' => translated.push_str("[^0-9]"),
                    'w' => translated.push_str("[A-Za-z0-9_]"),
                    'W' => translated.push_str("[^A-Za-z0-9_]"),
                    's' | 'S' => {
                        translated.push('[');
                        if escape == 'S' {
                            translated.push('^');
                        }
                        translated.push_str(space);
                        translated.push(']');
                    }
                    'p' | 'P' if input.starts_with("{digit}") => {
                        translated.push_str(if escape == 'p' { r"\p{Nd}" } else { r"\P{Nd}" });
                        input = &input["{digit}".len()..];
                    }
                    'b' if class => translated.push_str(r"\x08"),
                    'c' => {
                        let control = input
                            .as_bytes()
                            .first()
                            .copied()
                            .filter(u8::is_ascii_alphabetic)
                            .ok_or_else(|| SchemaError::InvalidRegex("invalid control escape".into()))?;
                        input = &input[1..];
                        use std::fmt::Write as _;
                        let _ = write!(translated, "\\x{:02X}", control % 32);
                    }
                    'k' if syntax_only && !class && input.starts_with('<') => {
                        let (name, rest) = input[1..].split_once('>').ok_or_else(|| {
                            SchemaError::InvalidRegex("unclosed named backreference".into())
                        })?;
                        references.insert(name);
                        translated.push_str("(?:x)");
                        input = rest;
                    }
                    '1'..='9' if syntax_only && !class => {
                        let digits = input.bytes().take_while(u8::is_ascii_digit).count();
                        let group =
                            format!("{escape}{}", &input[..digits])
                                .parse::<usize>()
                                .map_err(|_| {
                                    SchemaError::InvalidRegex("invalid numbered backreference".into())
                                })?;
                        numeric_references.insert(group);
                        translated.push_str("(?:x)");
                        input = &input[digits..];
                    }
                    '0' if !input.starts_with(|c: char| c.is_ascii_digit()) => translated.push_str(r"\x00"),
                    'a' | 'e' => return Err(SchemaError::InvalidRegex("unsupported ECMA-262 escape".into())),
                    '/' => translated.push('/'),
                    other => {
                        translated.push('\\');
                        translated.push(other);
                    }
                }
            }
            '[' if !class && input.starts_with("^]") => {
                translated.push_str("(?s:.)");
                input = &input[2..];
            }
            '[' if !class && input.starts_with(']') => {
                translated.push_str("[a&&b]");
                input = &input[1..];
            }
            '[' if class => translated.push_str(r"\["),
            '[' => {
                class = true;
                translated.push(c);
            }
            ']' if class => {
                class = false;
                translated.push(c);
            }
            '.' if !class => translated.push_str(r"[^\r\n\u2028\u2029]"),
            '&' | '~' if class => {
                translated.push('\\');
                translated.push(c);
            }
            '-' if class && input.starts_with('-') => translated.push_str(r"\-"),
            '(' if syntax_only
                && !class
                && (input.starts_with("?<=")
                    || input.starts_with("?<!")
                    || input.starts_with("?=")
                    || input.starts_with("?!")) =>
            {
                let prefix = if input.starts_with("?<") { 3 } else { 2 };
                input = &input[prefix..];
                translated.push_str("(?:");
            }
            '(' if !class
                && input.starts_with('?')
                && !input.starts_with("?:")
                && !input.starts_with("?<") =>
            {
                return Err(SchemaError::InvalidRegex("unsupported ECMA-262 group".into()));
            }
            other => translated.push(other),
        }
    }
    let regex = RegexBuilder::new(&translated)
        .size_limit(limits.max_regex_compiled_bytes)
        .dfa_size_limit(limits.max_regex_compiled_bytes)
        .build()
        .map_err(|error| {
            if matches!(error, regex::Error::CompiledTooBig(_)) {
                SchemaError::LimitExceeded("max_regex_compiled_bytes")
            } else {
                SchemaError::InvalidRegex(error.to_string())
            }
        })?;
    if references
        .iter()
        .any(|reference| !regex.capture_names().flatten().any(|name| name == *reference))
    {
        return Err(SchemaError::InvalidRegex("unknown named backreference".into()));
    }
    if numeric_references
        .iter()
        .any(|reference| *reference >= regex.captures_len())
    {
        return Err(SchemaError::InvalidRegex("unknown numbered backreference".into()));
    }
    Ok(regex)
}

fn fixed_regex(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

static DATE: LazyLock<Option<Regex>> = LazyLock::new(|| fixed_regex(r"\A([0-9]{4})-([0-9]{2})-([0-9]{2})\z"));
static TIME: LazyLock<Option<Regex>> = LazyLock::new(|| {
    fixed_regex(r"\A([0-9]{2}):([0-9]{2}):([0-9]{2})(?:\.[0-9]+)?(?:([Zz])|([+-])([0-9]{2}):([0-9]{2}))\z")
});
static DURATION: LazyLock<Option<Regex>> = LazyLock::new(|| {
    fixed_regex(
        r"\AP(?:[0-9]+W|(?:[0-9]+Y(?:[0-9]+M(?:[0-9]+D)?)?|[0-9]+M(?:[0-9]+D)?|[0-9]+D)?(?:T(?:[0-9]+H(?:[0-9]+M(?:[0-9]+S)?)?|[0-9]+M(?:[0-9]+S)?|[0-9]+S))?)\z",
    )
});
static PHONE: LazyLock<Option<Regex>> =
    LazyLock::new(|| fixed_regex(r"\A\+?(?:\([0-9]{3}\)|[0-9]{3}) [0-9]{3} [0-9]{4}\z"));
static STYLE: LazyLock<Option<Regex>> = LazyLock::new(|| fixed_regex(r"(?i)\A\s*[-a-z]+\s*:\s*.+\z"));
static TEMPLATE_VAR: LazyLock<Option<Regex>> = LazyLock::new(|| {
    fixed_regex(
        r"\A(?:[a-zA-Z0-9_]|%[0-9a-fA-F]{2})+(?:\.(?:[a-zA-Z0-9_]|%[0-9a-fA-F]{2})+)*(?:\*|:[1-9][0-9]{0,3})?\z",
    )
});

fn is_match(regex: &Option<Regex>, value: &str) -> bool {
    regex.as_ref().is_some_and(|regex| regex.is_match(value))
}

fn date(value: &str) -> Option<(u32, u32, u32)> {
    let parts = DATE.as_ref()?.captures(value)?;
    let year = parts.get(1)?.as_str().parse::<u32>().ok()?;
    let month = parts.get(2)?.as_str().parse::<u32>().ok()?;
    let day = parts.get(3)?.as_str().parse::<u32>().ok()?;
    let max = match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    (day != 0 && day <= max).then_some((year, month, day))
}

fn full_time(value: &str) -> Option<(i32, bool)> {
    let parts = TIME.as_ref()?.captures(value)?;
    let number = |index| {
        parts
            .get(index)
            .and_then(|part| part.as_str().parse::<i32>().ok())
    };
    let (hour, minute, second) = (number(1)?, number(2)?, number(3)?);
    let (offset_hour, offset_minute) = (number(6).unwrap_or(0), number(7).unwrap_or(0));
    if hour > 23 || minute > 59 || second > 60 || offset_hour > 23 || offset_minute > 59 {
        return None;
    }
    let offset = (60 * offset_hour + offset_minute)
        * if parts.get(5).is_some_and(|part| part.as_str() == "-") {
            -1
        } else {
            1
        };
    let utc_minutes = hour * 60 + minute - offset;
    (second != 60 || utc_minutes.rem_euclid(1440) == 1439).then_some((utc_minutes, second == 60))
}

fn date_time(value: &str) -> bool {
    let Some((date_part, time_part)) = value.split_once(['t', 'T']) else {
        return false;
    };
    let Some((_, month, day)) = date(date_part) else {
        return false;
    };
    let Some((utc_minutes, leap)) = full_time(time_part) else {
        return false;
    };
    if !leap {
        return true;
    }
    match utc_minutes.div_euclid(1440) {
        -1 => matches!((month, day), (1 | 7, 1)),
        0 => matches!((month, day), (6, 30) | (12, 31)),
        _ => false,
    }
}

fn local_time(value: &str) -> bool {
    value.len() == 8 && full_time(&format!("{value}Z")).is_some_and(|(_, leap)| !leap)
}

fn hostname(value: &str, international: bool) -> bool {
    if !international && !value.is_ascii() {
        return false;
    }
    let ascii;
    let value = if international
        || value
            .split('.')
            .any(|label| label.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("xn--")))
    {
        let Ok(result) = idna::domain_to_ascii_strict(value) else {
            return false;
        };
        let (unicode, valid) = idna::domain_to_unicode(&result);
        if valid.is_err() || !unicode.split('.').all(idna_label) {
            return false;
        }
        ascii = result;
        &ascii
    } else {
        value
    };
    value.len() <= 253
        && value.split('.').all(|label| {
            let bytes = label.as_bytes();
            !label.is_empty()
                && label.len() <= 63
                && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
                && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
                && bytes
                    .iter()
                    .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
        })
}

static IDNA_CHAR: LazyLock<Option<Regex>> =
    LazyLock::new(|| fixed_regex(r"\A[-\p{Ll}\p{Lu}\p{Lo}\p{Nd}\p{Lm}\p{Mn}\p{Mc}]\z"));
static GREEK: LazyLock<Option<Regex>> = LazyLock::new(|| fixed_regex(r"\p{Greek}"));
static HEBREW: LazyLock<Option<Regex>> = LazyLock::new(|| fixed_regex(r"\p{Hebrew}"));
static JAPANESE: LazyLock<Option<Regex>> =
    LazyLock::new(|| fixed_regex(r"[\p{Hiragana}\p{Katakana}\p{Han}]"));

fn script(regex: &Option<Regex>, character: Option<char>) -> bool {
    character.is_some_and(|c| is_match(regex, c.encode_utf8(&mut [0; 4])))
}

fn idna_label(label: &str) -> bool {
    // IDNA2008 adds contextual punctuation rules and exceptions above UTS #46 mapping.
    let mut chars = label.chars().peekable();
    let mut previous = None;
    while let Some(character) = chars.next() {
        let next = chars.peek().copied();
        let valid = match character {
            '\u{0640}' | '\u{07fa}' | '\u{302e}' | '\u{302f}' | '\u{3031}'..='\u{3035}' | '\u{303b}' => false,
            '·' => previous == Some('l') && next == Some('l'),
            '͵' => script(&GREEK, next),
            '׳' | '״' => script(&HEBREW, previous),
            '・' => is_match(&JAPANESE, label),
            '་' | '〇' | '۽' | '۾' | '\u{200c}' | '\u{200d}' => true,
            c => script(&IDNA_CHAR, Some(c)),
        };
        if !valid {
            return false;
        }
        previous = Some(character);
    }
    true
}

fn email(value: &str, international: bool, unicode_local: bool) -> bool {
    let Some((local, domain)) = value.rsplit_once('@') else {
        return false;
    };
    if local.is_empty() || local.len() > 64 || value.len() > 254 {
        return false;
    }
    let local_ok = if let Some(quoted) = local.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut escape = false;
        let mut valid = true;
        for c in quoted.chars() {
            valid &= (!c.is_control() || unicode_local && !c.is_ascii())
                && (escape || c != '"')
                && (c.is_ascii() || unicode_local && !escape);
            escape = c == '\\' && !escape;
        }
        valid && !escape
    } else {
        local.split('.').all(|atom| {
            !atom.is_empty()
                && atom.chars().all(|c| {
                    c.is_ascii_alphanumeric()
                        || "!#$%&'*+-/=?^_`{|}~".contains(c)
                        || (unicode_local && !c.is_ascii())
                })
        })
    };
    let domain_ok = if let Some(literal) = domain.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        literal.parse::<Ipv4Addr>().is_ok()
            || literal
                .get(..5)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("ipv6:"))
                && literal[5..].parse::<Ipv6Addr>().is_ok()
    } else {
        !domain.ends_with('.') && hostname(domain, international)
    };
    local_ok && domain_ok
}

fn pointer(value: &str) -> bool {
    value.is_empty()
        || (value.starts_with('/')
            && value
                .split('/')
                .skip(1)
                .all(|part| JsonPointer::unescape(part).is_some()))
}

fn relative_pointer(value: &str) -> bool {
    let digits = value.bytes().take_while(u8::is_ascii_digit).count();
    digits != 0
        && (digits == 1 || !value.starts_with('0'))
        && (&value[digits..] == "#" || pointer(&value[digits..]))
}

fn uri_template(mut value: &str) -> bool {
    loop {
        let (literal, expression) = value
            .split_once('{')
            .map_or((value, None), |(literal, expression)| (literal, Some(expression)));
        let mut chars = literal.chars();
        while let Some(c) = chars.next() {
            if c == '%' {
                if !chars.next().is_some_and(|c| c.is_ascii_hexdigit())
                    || !chars.next().is_some_and(|c| c.is_ascii_hexdigit())
                {
                    return false;
                }
            } else if c.is_control() || c.is_whitespace() || "\"<>\\^`{|}".contains(c) {
                return false;
            }
        }
        let Some(expression) = expression else {
            return true;
        };
        let Some((variables, rest)) = expression.split_once('}') else {
            return false;
        };
        let variables = variables
            .strip_prefix(['+', '#', '.', '/', ';', '?', '&', '=', ',', '!', '@', '|'])
            .unwrap_or(variables);
        if !variables.split(',').all(|part| is_match(&TEMPLATE_VAR, part)) {
            return false;
        }
        value = rest;
    }
}

fn uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

pub(crate) fn check(
    value: &Value,
    format: &str,
    dialect: Option<Draft>,
    limits: SecurityLimits,
) -> Result<Option<C>, SchemaError> {
    let Some(value) = value.as_str() else {
        return Ok(None);
    };
    let modern = dialect.is_some_and(|draft| draft >= Draft::Draft7);
    let (valid, error) = match format {
        "date" => (date(value).is_some(), C::DateFormat),
        "time" if modern => (full_time(value).is_some(), C::TimeFormat),
        "time" => (local_time(value), C::TimeFormat),
        "date-time" => (date_time(value), C::DateTimeFormat),
        "utc-millisec" => (
            value.parse::<i64>().is_ok_and(|n| n.to_string() == value),
            C::DateUtcFormat,
        ),
        "duration" if dialect == Some(Draft::Draft2019_09) => {
            (value != "P" && is_match(&DURATION, value), C::DurationFormat)
        }
        "email" => (
            email(value, false, dialect.is_none() || dialect == Some(Draft::Draft3)),
            C::EmailFormat,
        ),
        "idn-email" if modern => (email(value, true, true), C::EmailFormat),
        "hostname" | "host-name" => (hostname(value, false), C::StyleHostName),
        "idn-hostname" if modern => (hostname(value, true), C::StyleHostName),
        "ipv4" | "ip-address" => (value.parse::<Ipv4Addr>().is_ok(), C::IpFormat),
        "ipv6" => (value.parse::<Ipv6Addr>().is_ok(), C::IpFormat),
        "uri" => (
            uri::parse(value, false).is_some_and(|p| p.scheme.is_some()),
            C::UrlFormat,
        ),
        "uri-reference" | "uriref" => (uri::parse(value, false).is_some(), C::UrlFormat),
        "iri" if modern => (
            uri::parse(value, true).is_some_and(|p| p.scheme.is_some()),
            C::UrlFormat,
        ),
        "iri-reference" if modern => (uri::parse(value, true).is_some(), C::UrlRefFormat),
        "uri-template" if dialect.is_some_and(|draft| draft >= Draft::Draft6) => {
            (uri_template(value), C::UriTemplateFormat)
        }
        "json-pointer" if dialect.is_some_and(|draft| draft >= Draft::Draft6) => {
            (pointer(value), C::JsonPointerFormat)
        }
        "relative-json-pointer" if modern => (relative_pointer(value), C::RelativeJsonPointerFormat),
        "uuid" if dialect == Some(Draft::Draft2019_09) => (uuid(value), C::UuidFormat),
        "regex" => match compile_ecma(value, limits, true) {
            Ok(_) => (true, C::RegexFormat),
            Err(SchemaError::InvalidRegex(_)) => (false, C::RegexFormat),
            Err(error) => return Err(error),
        },
        "color" => {
            let named = [
                "aqua", "black", "blue", "fuchsia", "gray", "green", "lime", "maroon", "navy", "olive",
                "orange", "purple", "red", "silver", "teal", "white", "yellow",
            ];
            let hex = value
                .strip_prefix('#')
                .is_some_and(|s| matches!(s.len(), 3 | 6) && s.bytes().all(|b| b.is_ascii_hexdigit()));
            (
                hex || named.iter().any(|name| value.eq_ignore_ascii_case(name)),
                C::ColorFormat,
            )
        }
        "style" => (
            value
                .trim_end_matches(';')
                .split(';')
                .all(|entry| is_match(&STYLE, entry)),
            C::StyleFormat,
        ),
        "phone" => (is_match(&PHONE, value), C::PhoneFormat),
        _ => return Ok(None),
    };
    Ok((!valid).then_some(error))
}
