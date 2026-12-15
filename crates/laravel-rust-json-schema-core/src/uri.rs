use crate::SchemaError;
use std::net::Ipv6Addr;

/// Components of an RFC 3986 URI reference, as parsed by PHP's `UriResolver::parse`.
///
/// An absent delimiter is represented by `None`. An empty component after a delimiter
/// is represented by `Some(String::new())`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct UriParts {
    /// The scheme before the first colon.
    pub scheme: Option<String>,
    /// The authority after the double slash.
    pub authority: Option<String>,
    /// The path, which may be empty.
    pub path: String,
    /// The query after the question mark.
    pub query: Option<String>,
    /// The fragment after the number sign.
    pub fragment: Option<String>,
}

/// RFC 3986 URI reference operations corresponding to PHP's `Uri\UriResolver`.
#[derive(Clone, Copy, Debug, Default)]
pub struct UriResolver;

impl UriResolver {
    /// Splits a URI reference into components, like PHP's `parse`.
    pub fn parse(uri: &str) -> Result<UriParts, SchemaError> {
        parse(uri, false).ok_or_else(|| SchemaError::UriResolution(uri.into()))
    }

    /// Combines components, like PHP's `generate`.
    pub fn generate(parts: &UriParts) -> String {
        let mut uri = String::new();
        if let Some(scheme) = &parts.scheme {
            uri.push_str(scheme);
            uri.push(':');
        }
        if let Some(authority) = &parts.authority {
            uri.push_str("//");
            uri.push_str(authority);
        }
        uri.push_str(&parts.path);
        if let Some(query) = &parts.query {
            uri.push('?');
            uri.push_str(query);
        }
        if let Some(fragment) = &parts.fragment {
            uri.push('#');
            uri.push_str(fragment);
        }
        uri
    }

    /// Resolves `uri` against `base`, like PHP's `resolve`.
    ///
    /// ```
    /// # use laravel_rust_json_schema_core::UriResolver;
    /// assert_eq!(UriResolver::resolve("../b", "https://example.test/a/c")?, "https://example.test/b");
    /// # Ok::<(), laravel_rust_json_schema_core::SchemaError>(())
    /// ```
    pub fn resolve(uri: &str, base: &str) -> Result<String, SchemaError> {
        let mut target = Self::parse(uri)?;
        let base = Self::parse(base)?;
        if target.scheme.is_none() {
            target.scheme = base.scheme;
            if target.authority.is_none() {
                target.authority = base.authority;
                if target.path.is_empty() {
                    target.path = base.path;
                    target.query = target.query.or(base.query);
                    return Ok(Self::generate(&target));
                }
                if !target.path.starts_with('/') {
                    let prefix = base.path.rsplit_once('/').map_or(
                        if target.authority.is_some() && base.path.is_empty() {
                            "/"
                        } else {
                            ""
                        },
                        |(prefix, _)| &base.path[..prefix.len() + 1],
                    );
                    target.path.insert_str(0, prefix);
                }
            }
        }
        target.path = normalize_path(&target.path);
        Ok(Self::generate(&target))
    }

    /// Tests whether a URI reference can be parsed, like PHP's `isValid`.
    pub fn is_valid(uri: &str) -> bool {
        parse(uri, false).is_some()
    }
}

pub(crate) fn parse(uri: &str, iri: bool) -> Option<UriParts> {
    let (main, fragment) = split(uri, '#');
    let (main, query) = split(main, '?');
    let first = main.split('/').next()?;
    let (scheme, main) = if let Some((scheme, rest)) = main.split_once(':').filter(|_| first.contains(':')) {
        let mut bytes = scheme.bytes();
        if !bytes.next()?.is_ascii_alphabetic()
            || !bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            return None;
        }
        (Some(scheme), rest)
    } else {
        (None, main)
    };
    let (authority, path) = match main.strip_prefix("//") {
        Some(rest) => match rest.find('/') {
            Some(index) => (Some(&rest[..index]), &rest[index..]),
            None => (Some(rest), ""),
        },
        None => (None, main),
    };
    if !authority.is_none_or(|value| valid_authority(value, iri))
        || !valid_chars(path, iri, |byte| is_pchar(byte) || byte == b'/')
        || ![query, fragment]
            .into_iter()
            .enumerate()
            .all(|(index, component)| {
                component.is_none_or(|value| {
                    valid_chars_with_private_use(value, iri, index == 0, |byte| {
                        is_pchar(byte) || matches!(byte, b'/' | b'?')
                    })
                })
            })
    {
        return None;
    }
    Some(UriParts {
        scheme: scheme.map(str::to_owned),
        authority: authority.map(str::to_owned),
        path: path.into(),
        query: query.map(str::to_owned),
        fragment: fragment.map(str::to_owned),
    })
}

fn split(input: &str, separator: char) -> (&str, Option<&str>) {
    input
        .split_once(separator)
        .map_or((input, None), |(before, after)| (before, Some(after)))
}

pub(crate) fn is_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-._~".contains(&byte)
}

fn is_sub_delimiter(byte: u8) -> bool {
    b"!$&'()*+,;=".contains(&byte)
}

pub(crate) fn is_pchar(byte: u8) -> bool {
    is_unreserved(byte) || is_sub_delimiter(byte) || matches!(byte, b':' | b'@')
}

fn valid_chars(value: &str, iri: bool, ascii: impl Fn(u8) -> bool) -> bool {
    valid_chars_with_private_use(value, iri, false, ascii)
}

fn valid_chars_with_private_use(value: &str, iri: bool, private: bool, ascii: impl Fn(u8) -> bool) -> bool {
    let mut chars = value.chars();
    while let Some(character) = chars.next() {
        if character == '%' {
            if !chars.next().is_some_and(|c| c.is_ascii_hexdigit())
                || !chars.next().is_some_and(|c| c.is_ascii_hexdigit())
            {
                return false;
            }
        } else if character.is_ascii() {
            if !ascii(character as u8) {
                return false;
            }
        } else if !iri
            || !(matches!(u32::from(character), 0xA0..=0xD7FF | 0xF900..=0xFDCF | 0xFDF0..=0xFFEF | 0x10000..=0xEFFFD)
                || private
                    && matches!(u32::from(character), 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD))
            || u32::from(character) & 0xFFFF >= 0xFFFE
        {
            return false;
        }
    }
    true
}

fn valid_authority(authority: &str, iri: bool) -> bool {
    let (user, host_port) = authority
        .split_once('@')
        .map_or((None, authority), |(user, host)| (Some(user), host));
    if !user.is_none_or(|user| {
        valid_chars(user, iri, |b| {
            is_unreserved(b) || is_sub_delimiter(b) || b == b':'
        })
    }) {
        return false;
    }
    if let Some(literal) = host_port.strip_prefix('[') {
        let Some((host, port)) = literal.split_once(']') else {
            return false;
        };
        let ip = host.parse::<Ipv6Addr>().is_ok()
            || host
                .strip_prefix(['v', 'V'])
                .and_then(|host| host.split_once('.'))
                .is_some_and(|(version, address)| {
                    !version.is_empty()
                        && version.bytes().all(|b| b.is_ascii_hexdigit())
                        && !address.is_empty()
                        && address
                            .bytes()
                            .all(|b| is_unreserved(b) || is_sub_delimiter(b) || b == b':')
                });
        return ip && (port.is_empty() || port.strip_prefix(':').is_some_and(valid_port));
    }
    let (host, port) = split(host_port, ':');
    valid_chars(host, iri, |b| is_unreserved(b) || is_sub_delimiter(b)) && port.is_none_or(valid_port)
}

fn valid_port(port: &str) -> bool {
    port.bytes().all(|b| b.is_ascii_digit())
}

fn normalize_path(path: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    let mut input = path.split('/').peekable();
    while let Some(segment) = input.next() {
        match segment {
            "." => {
                if input.peek().is_none() {
                    segments.push("");
                }
            }
            ".." => {
                if segments.len() > 1 || segments.first().is_some_and(|first| !first.is_empty()) {
                    segments.pop();
                }
                if input.peek().is_none() {
                    segments.push("");
                }
            }
            _ => segments.push(segment),
        }
    }
    segments.join("/")
}
