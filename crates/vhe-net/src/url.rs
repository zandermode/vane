//! Zero-dependency URL parser with the subset needed by the HTTP/1.1 client.
//!
//! Supported forms: `scheme://[user[:password]@]host[:port][/path][?query][#fragment]`
//! and opaque `scheme:path` URLs. IPv6 literals must be bracketed. Percent
//! decoding is provided for callers that need it but is not applied to the
//! stored components.

use std::fmt;

/// Errors produced while parsing or resolving a URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlError {
    Empty,
    MissingScheme,
    InvalidScheme(String),
    InvalidPort(String),
    MissingHost,
    InvalidIpv6,
}

impl fmt::Display for UrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UrlError::Empty => write!(f, "empty URL"),
            UrlError::MissingScheme => write!(f, "URL is missing a scheme"),
            UrlError::InvalidScheme(scheme) => write!(f, "invalid URL scheme '{scheme}'"),
            UrlError::InvalidPort(port) => write!(f, "invalid URL port '{port}'"),
            UrlError::MissingHost => write!(f, "URL is missing a host"),
            UrlError::InvalidIpv6 => write!(f, "invalid IPv6 host in URL"),
        }
    }
}

impl std::error::Error for UrlError {}

/// Return the default TCP port for a known scheme.
pub fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    }
}

/// A parsed URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub scheme: String,
    pub username: String,
    pub password: String,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub path: String,
    pub query: Option<String>,
    pub fragment: Option<String>,
}

impl Url {
    /// Parse an absolute URL. Relative references should go through
    /// [`Url::resolve`] instead.
    pub fn parse(input: &str) -> Result<Url, UrlError> {
        let input = input.trim();
        if input.is_empty() {
            return Err(UrlError::Empty);
        }
        let colon = input.find(':').ok_or(UrlError::MissingScheme)?;
        let scheme = &input[..colon];
        if !is_valid_scheme(scheme) {
            return Err(UrlError::InvalidScheme(scheme.to_owned()));
        }
        let scheme = scheme.to_ascii_lowercase();
        let mut rest = &input[colon + 1..];

        let mut fragment = None;
        if let Some(index) = rest.find('#') {
            fragment = Some(rest[index + 1..].to_owned());
            rest = &rest[..index];
        }
        let mut query = None;
        if let Some(index) = rest.find('?') {
            query = Some(rest[index + 1..].to_owned());
            rest = &rest[..index];
        }

        let (username, password, host, port, path) = if let Some(after) = rest.strip_prefix("//") {
            let (authority, path) = match after.find('/') {
                Some(index) => (&after[..index], &after[index..]),
                None => (after, ""),
            };
            let (userinfo, host_port) = match authority.rfind('@') {
                Some(index) => (Some(&authority[..index]), &authority[index + 1..]),
                None => (None, authority),
            };
            let (mut username, mut password) = (String::new(), String::new());
            if let Some(info) = userinfo {
                match info.split_once(':') {
                    Some((user, pass)) => {
                        username = user.to_owned();
                        password = pass.to_owned();
                    }
                    None => username = info.to_owned(),
                }
            }
            let (host, port) = parse_host_port(host_port)?;
            let path = if path.is_empty() { "/" } else { path };
            (username, password, host, port, path.to_owned())
        } else {
            let path = if rest.is_empty() { "/" } else { rest };
            (String::new(), String::new(), None, None, path.to_owned())
        };

        let url = Url {
            scheme,
            username,
            password,
            host,
            port,
            path: normalize_path(&path),
            query,
            fragment,
        };
        if matches!(url.scheme.as_str(), "http" | "https") && url.host.is_none() {
            return Err(UrlError::MissingHost);
        }
        Ok(url)
    }

    /// Resolve a relative reference against this URL.
    pub fn resolve(&self, reference: &str) -> Result<Url, UrlError> {
        let reference = reference.trim();
        if reference.is_empty() {
            return Ok(self.clone());
        }
        if let Some(colon) = reference.find(':') {
            let candidate = &reference[..colon];
            if !candidate.contains(['/', '?', '#']) && is_valid_scheme(candidate) {
                return Url::parse(reference);
            }
        }
        if reference.starts_with("//") {
            return Url::parse(&format!("{}:{}", self.scheme, reference));
        }

        let mut rest = reference;
        let mut fragment = None;
        if let Some(index) = rest.find('#') {
            fragment = Some(rest[index + 1..].to_owned());
            rest = &rest[..index];
        }
        let mut had_query = false;
        let mut query = None;
        if let Some(index) = rest.find('?') {
            had_query = true;
            query = Some(rest[index + 1..].to_owned());
            rest = &rest[..index];
        }
        let path_part = rest;

        let mut resolved = self.clone();
        resolved.fragment = fragment;
        if path_part.is_empty() {
            if had_query {
                resolved.query = query;
            }
            return Ok(resolved);
        }

        let path = if path_part.starts_with('/') {
            normalize_path(path_part)
        } else {
            let base_dir = match self.path.rfind('/') {
                Some(index) => &self.path[..=index],
                None => "/",
            };
            normalize_path(&format!("{base_dir}{path_part}"))
        };
        resolved.path = path;
        resolved.query = if had_query { query } else { None };
        Ok(resolved)
    }

    /// Host header value, including a non-default port when present.
    pub fn host_header(&self) -> String {
        let host = self.host.as_deref().unwrap_or("");
        match self.port {
            Some(port) if Some(port) != default_port(&self.scheme) => format!("{host}:{port}"),
            _ => host.to_owned(),
        }
    }

    /// Serialized origin (`scheme://host[:port]`).
    pub fn origin(&self) -> String {
        format!("{}://{}", self.scheme, self.host_header())
    }

    /// Request target used on the HTTP request line.
    pub fn request_target(&self) -> String {
        let path = if self.path.is_empty() {
            "/"
        } else {
            &self.path
        };
        match &self.query {
            Some(query) => format!("{path}?{query}"),
            None => path.to_owned(),
        }
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://", self.scheme)?;
        if !self.username.is_empty() {
            write!(f, "{}", self.username)?;
            if !self.password.is_empty() {
                write!(f, ":{}", self.password)?;
            }
            write!(f, "@")?;
        }
        if let Some(host) = &self.host {
            write!(f, "{host}")?;
        }
        if let Some(port) = self
            .port
            .filter(|port| Some(*port) != default_port(&self.scheme))
        {
            write!(f, ":{port}")?;
        }
        write!(
            f,
            "{}",
            if self.path.is_empty() {
                "/"
            } else {
                &self.path
            }
        )?;
        if let Some(query) = &self.query {
            write!(f, "?{query}")?;
        }
        if let Some(fragment) = &self.fragment {
            write!(f, "#{fragment}")?;
        }
        Ok(())
    }
}

/// Decode `%XX` sequences. Invalid escapes are copied verbatim.
pub fn percent_decode(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
            {
                output.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        output.push(bytes[index]);
        index += 1;
    }
    output
}

/// Lossy UTF-8 decoding of [`percent_decode`] output.
pub fn percent_decode_lossy(input: &str) -> String {
    String::from_utf8_lossy(&percent_decode(input)).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn is_valid_scheme(scheme: &str) -> bool {
    let mut chars = scheme.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
}

fn parse_host_port(input: &str) -> Result<(Option<String>, Option<u16>), UrlError> {
    if input.is_empty() {
        return Ok((None, None));
    }
    if let Some(rest) = input.strip_prefix('[') {
        let close = rest.find(']').ok_or(UrlError::InvalidIpv6)?;
        let host = &rest[..close];
        let after = &rest[close + 1..];
        let port = if let Some(value) = after.strip_prefix(':') {
            Some(parse_port(value)?)
        } else if after.is_empty() {
            None
        } else {
            return Err(UrlError::InvalidIpv6);
        };
        return Ok((Some(format!("[{host}]")), port));
    }
    if let Some((host, value)) = input.rsplit_once(':') {
        return Ok((Some(host.to_ascii_lowercase()), Some(parse_port(value)?)));
    }
    Ok((Some(input.to_ascii_lowercase()), None))
}

fn parse_port(value: &str) -> Result<u16, UrlError> {
    value
        .parse()
        .map_err(|_| UrlError::InvalidPort(value.to_owned()))
}

/// Normalize `.` and `..` path segments without escaping above the root.
fn normalize_path(path: &str) -> String {
    let absolute = path.starts_with('/');
    let trailing_slash = path.ends_with('/')
        || path.ends_with("/.")
        || path.ends_with("/..")
        || path == "."
        || path == "..";
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let mut output = String::new();
    if absolute {
        output.push('/');
    }
    output.push_str(&segments.join("/"));
    if trailing_slash && !output.ends_with('/') {
        output.push('/');
    }
    if output.is_empty() {
        output.push('/');
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_absolute_http_url() {
        let url = Url::parse("HTTP://user:pass@Example.COM:8080/a/b?x=1#frag").unwrap();
        assert_eq!(url.scheme, "http");
        assert_eq!(url.username, "user");
        assert_eq!(url.password, "pass");
        assert_eq!(url.host.as_deref(), Some("example.com"));
        assert_eq!(url.port, Some(8080));
        assert_eq!(url.path, "/a/b");
        assert_eq!(url.query.as_deref(), Some("x=1"));
        assert_eq!(url.fragment.as_deref(), Some("frag"));
        assert_eq!(url.host_header(), "example.com:8080");
        assert_eq!(url.request_target(), "/a/b?x=1");
        assert_eq!(url.origin(), "http://example.com:8080");
    }

    #[test]
    fn applies_default_paths_and_ports() {
        let url = Url::parse("http://example.com").unwrap();
        assert_eq!(url.path, "/");
        assert_eq!(url.port, None);
        assert_eq!(url.host_header(), "example.com");
        assert_eq!(url.request_target(), "/");
        assert_eq!(url.to_string(), "http://example.com/");

        let url = Url::parse("https://example.com:443/x").unwrap();
        assert_eq!(url.host_header(), "example.com");
        assert_eq!(url.to_string(), "https://example.com/x");
    }

    #[test]
    fn parses_ipv6_literals() {
        let url = Url::parse("http://[::1]:8080/").unwrap();
        assert_eq!(url.host.as_deref(), Some("[::1]"));
        assert_eq!(url.port, Some(8080));
        assert_eq!(url.host_header(), "[::1]:8080");
        assert!(Url::parse("http://[::1/").is_err());
    }

    #[test]
    fn rejects_malformed_urls() {
        assert_eq!(Url::parse(""), Err(UrlError::Empty));
        assert_eq!(Url::parse("example.com/x"), Err(UrlError::MissingScheme));
        assert!(matches!(
            Url::parse("1http://x/"),
            Err(UrlError::InvalidScheme(_))
        ));
        assert_eq!(Url::parse("http://"), Err(UrlError::MissingHost));
        assert!(matches!(
            Url::parse("http://host:abc/"),
            Err(UrlError::InvalidPort(_))
        ));
    }

    #[test]
    fn resolves_relative_references() {
        let base = Url::parse("http://example.com/a/b/c?q=1#old").unwrap();
        assert_eq!(
            base.resolve("d").unwrap().to_string(),
            "http://example.com/a/b/d"
        );
        assert_eq!(
            base.resolve("./d").unwrap().to_string(),
            "http://example.com/a/b/d"
        );
        assert_eq!(
            base.resolve("../d").unwrap().to_string(),
            "http://example.com/a/d"
        );
        assert_eq!(
            base.resolve("/x/../y").unwrap().to_string(),
            "http://example.com/y"
        );
        assert_eq!(
            base.resolve("?q=2").unwrap().to_string(),
            "http://example.com/a/b/c?q=2"
        );
        assert_eq!(
            base.resolve("#new").unwrap().to_string(),
            "http://example.com/a/b/c?q=1#new"
        );
        assert_eq!(
            base.resolve("//cdn.example.com/z").unwrap().to_string(),
            "http://cdn.example.com/z"
        );
        assert_eq!(
            base.resolve("https://other.example.org/p")
                .unwrap()
                .to_string(),
            "https://other.example.org/p"
        );
    }

    #[test]
    fn keeps_trailing_slash_when_resolving_dot_segments() {
        let base = Url::parse("http://example.com/a/b/").unwrap();
        assert_eq!(base.resolve("..").unwrap().path, "/a/");
        assert_eq!(base.resolve(".").unwrap().path, "/a/b/");
    }

    #[test]
    fn decodes_percent_escapes() {
        assert_eq!(percent_decode("a%20b%2Fc"), b"a b/c");
        assert_eq!(percent_decode("%"), b"%");
        assert_eq!(percent_decode("%zz"), b"%zz");
        assert_eq!(percent_decode_lossy("%E4%BD%A0%E5%A5%BD"), "你好");
    }
}
