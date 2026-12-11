//! RFC 6265 cookie storage with tab-separated file persistence.

use std::fs;
use std::io;
use std::path::Path;

use vhe_net::Url;

/// A stored cookie. Times are Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub host_only: bool,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub expires_at: Option<u64>,
}

impl Cookie {
    pub fn is_expired(&self, now: u64) -> bool {
        matches!(self.expires_at, Some(expires) if expires <= now)
    }
}

/// A collection of cookies with domain/path/secure matching.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CookieJar {
    cookies: Vec<Cookie>,
}

impl CookieJar {
    pub fn new() -> Self {
        CookieJar::default()
    }

    pub fn len(&self) -> usize {
        self.cookies.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cookies.is_empty()
    }

    pub fn cookies(&self) -> &[Cookie] {
        &self.cookies
    }

    pub fn clear(&mut self) {
        self.cookies.clear();
    }

    pub fn remove_expired(&mut self, now: u64) {
        self.cookies.retain(|cookie| !cookie.is_expired(now));
    }

    /// Apply a `Set-Cookie` header value received from `url`.
    pub fn set_from_response(&mut self, url: &Url, header: &str, now: u64) {
        let Some(host) = url.host.as_deref() else {
            return;
        };
        let host = host.to_ascii_lowercase();
        let mut parts = header.split(';');
        let pair = parts.next().unwrap_or("").trim();
        let Some((name, value)) = pair.split_once('=') else {
            return;
        };
        let name = name.trim();
        if !is_valid_cookie_name(name) {
            return;
        }
        let mut cookie = Cookie {
            name: name.to_owned(),
            value: value.trim().to_owned(),
            domain: host.clone(),
            host_only: true,
            path: default_path(&url.path),
            secure: false,
            http_only: false,
            expires_at: None,
        };
        let mut rejected = false;
        for attribute in parts {
            let (key, value) = match attribute.split_once('=') {
                Some((key, value)) => (key.trim(), value.trim()),
                None => (attribute.trim(), ""),
            };
            match key.to_ascii_lowercase().as_str() {
                "domain" => {
                    let domain = value.trim_start_matches('.').to_ascii_lowercase();
                    if !domain.is_empty()
                        && is_valid_domain(&domain)
                        && domain_match(&host, &domain)
                    {
                        cookie.domain = domain;
                        cookie.host_only = false;
                    } else {
                        rejected = true;
                    }
                }
                "path" => {
                    if value.starts_with('/') {
                        cookie.path = value.to_owned();
                    }
                }
                "max-age" => {
                    if let Ok(seconds) = value.parse::<i64>() {
                        cookie.expires_at = Some(if seconds <= 0 {
                            0
                        } else {
                            now.saturating_add(seconds as u64)
                        });
                    }
                }
                "expires" => {
                    if cookie.expires_at.is_none() {
                        cookie.expires_at = parse_expires(value);
                    }
                }
                "secure" => cookie.secure = true,
                "httponly" => cookie.http_only = true,
                _ => {}
            }
        }
        if rejected {
            return;
        }
        self.cookies.retain(|existing| {
            !(existing.name == cookie.name
                && existing.domain == cookie.domain
                && existing.path == cookie.path)
        });
        if cookie.expires_at != Some(0) {
            self.cookies.push(cookie);
        }
    }

    /// Build a `Cookie` request header for `url`, or `None` when no cookie
    /// matches. Longer paths come first.
    pub fn cookie_header(&self, url: &Url, now: u64) -> Option<String> {
        let host = url.host.as_deref()?.to_ascii_lowercase();
        let path = if url.path.is_empty() { "/" } else { &url.path };
        let mut matched: Vec<&Cookie> = self
            .cookies
            .iter()
            .filter(|cookie| {
                if cookie.is_expired(now) {
                    return false;
                }
                let domain_ok = if cookie.host_only {
                    host == cookie.domain
                } else {
                    domain_match(&host, &cookie.domain)
                };
                domain_ok
                    && path_match(path, &cookie.path)
                    && (!cookie.secure || url.scheme == "https")
            })
            .collect();
        if matched.is_empty() {
            return None;
        }
        matched.sort_by_key(|cookie| std::cmp::Reverse(cookie.path.len()));
        Some(
            matched
                .iter()
                .map(|cookie| format!("{}={}", cookie.name, cookie.value))
                .collect::<Vec<_>>()
                .join("; "),
        )
    }

    /// Persist the jar as tab-separated records.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        fs::write(path, self.to_tsv())
    }

    /// Serialise the jar as the tab-separated records written by
    /// [`CookieJar::save`], so it can also live inside a VANTHEOR FS volume.
    pub fn to_tsv(&self) -> String {
        let mut output = String::new();
        for cookie in &self.cookies {
            output.push_str(&escape(&cookie.name));
            output.push('\t');
            output.push_str(&escape(&cookie.value));
            output.push('\t');
            output.push_str(&escape(&cookie.domain));
            output.push('\t');
            output.push(if cookie.host_only { '1' } else { '0' });
            output.push('\t');
            output.push_str(&escape(&cookie.path));
            output.push('\t');
            output.push(if cookie.secure { '1' } else { '0' });
            output.push('\t');
            output.push(if cookie.http_only { '1' } else { '0' });
            output.push('\t');
            match cookie.expires_at {
                Some(expires) => output.push_str(&expires.to_string()),
                None => output.push('-'),
            }
            output.push('\n');
        }
        output
    }

    /// Load a jar written by [`CookieJar::save`]. Malformed lines are skipped.
    pub fn load(path: &Path) -> io::Result<Self> {
        Ok(Self::from_tsv(&fs::read_to_string(path)?))
    }

    /// Parse records produced by [`CookieJar::to_tsv`]; malformed lines are
    /// skipped.
    pub fn from_tsv(text: &str) -> Self {
        let mut jar = CookieJar::new();
        for line in text.lines().filter(|line| !line.is_empty()) {
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() != 8 {
                continue;
            }
            let Some(name) = unescape(fields[0]) else {
                continue;
            };
            let Some(value) = unescape(fields[1]) else {
                continue;
            };
            let Some(domain) = unescape(fields[2]) else {
                continue;
            };
            let Some(path) = unescape(fields[4]) else {
                continue;
            };
            let expires_at = if fields[7] == "-" {
                None
            } else {
                match fields[7].parse::<u64>() {
                    Ok(seconds) => Some(seconds),
                    Err(_) => continue,
                }
            };
            jar.cookies.push(Cookie {
                name,
                value,
                domain,
                host_only: fields[3] == "1",
                path,
                secure: fields[5] == "1",
                http_only: fields[6] == "1",
                expires_at,
            });
        }
        jar
    }
}

fn domain_match(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}"))
}

fn path_match(request_path: &str, cookie_path: &str) -> bool {
    if request_path == cookie_path {
        return true;
    }
    if !request_path.starts_with(cookie_path) {
        return false;
    }
    cookie_path.ends_with('/') || request_path.as_bytes().get(cookie_path.len()) == Some(&b'/')
}

fn default_path(path: &str) -> String {
    if !path.starts_with('/') {
        return "/".to_owned();
    }
    match path.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(index) => path[..index].to_owned(),
    }
}

fn is_valid_cookie_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
            byte > 0x20
                && byte < 0x7f
                && !matches!(
                    byte,
                    b'(' | b')'
                        | b'<'
                        | b'>'
                        | b'@'
                        | b','
                        | b';'
                        | b':'
                        | b'\\'
                        | b'"'
                        | b'/'
                        | b'['
                        | b']'
                        | b'?'
                        | b'='
                        | b'{'
                        | b'}'
                )
        })
}

fn is_valid_domain(domain: &str) -> bool {
    domain.contains('.')
        && domain
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

/// Parse an RFC 1123/1036 style `Expires` value into Unix seconds.
fn parse_expires(value: &str) -> Option<u64> {
    let mut day = None;
    let mut month = None;
    let mut year = None;
    let mut time = None;
    for token in value
        .split([' ', ',', '-'])
        .filter(|token| !token.is_empty())
    {
        if let Some(seconds) = parse_time(token) {
            time = Some(seconds);
        } else if let Some(month_number) = month_number(token) {
            month = Some(month_number);
        } else if let Ok(number) = token.parse::<u32>() {
            if number >= 1970 {
                year = Some(number);
            } else if day.is_none() && (1..=31).contains(&number) {
                day = Some(number);
            }
        }
    }
    let (day, month, year, seconds) = (day?, month?, year?, time?);
    let days = days_from_civil(i64::from(year), month, day);
    let unix = days * 86_400 + i64::from(seconds);
    if unix < 0 { None } else { Some(unix as u64) }
}

fn parse_time(token: &str) -> Option<u32> {
    let mut parts = token.split(':');
    let hours: u32 = parts.next()?.parse().ok()?;
    let minutes: u32 = parts.next()?.parse().ok()?;
    let seconds: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || hours > 23 || minutes > 59 || seconds > 59 {
        return None;
    }
    Some(hours * 3600 + minutes * 60 + seconds)
}

fn month_number(token: &str) -> Option<u32> {
    match token.to_ascii_lowercase().as_str() {
        "jan" => Some(1),
        "feb" => Some(2),
        "mar" => Some(3),
        "apr" => Some(4),
        "may" => Some(5),
        "jun" => Some(6),
        "jul" => Some(7),
        "aug" => Some(8),
        "sep" => Some(9),
        "oct" => Some(10),
        "nov" => Some(11),
        "dec" => Some(12),
        _ => None,
    }
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = if month > 2 { month - 3 } else { month + 9 } as i64;
    let day_of_year = (153 * month_prime + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn escape(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => output.push_str("\\\\"),
            '\t' => output.push_str("\\t"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            other => output.push(other),
        }
    }
    output
}

fn unescape(value: &str) -> Option<String> {
    let mut output = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            output.push(ch);
            continue;
        }
        match chars.next()? {
            '\\' => output.push('\\'),
            't' => output.push('\t'),
            'n' => output.push('\n'),
            'r' => output.push('\r'),
            _ => return None,
        }
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn temp_path() -> std::path::PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("vhe-cookie-{}-{id}.tsv", std::process::id()))
    }

    #[test]
    fn stores_and_matches_by_domain_and_path() {
        let mut jar = CookieJar::new();
        jar.set_from_response(
            &url("http://www.example.com/a/b/page"),
            "id=42; Path=/a; HttpOnly",
            1_000,
        );
        assert_eq!(
            jar.cookie_header(&url("http://www.example.com/a/c"), 1_000)
                .as_deref(),
            Some("id=42")
        );
        assert_eq!(
            jar.cookie_header(&url("http://www.example.com/b"), 1_000),
            None
        );
        assert_eq!(
            jar.cookie_header(&url("http://example.com/a"), 1_000),
            None,
            "host-only cookie must not leak to the parent domain"
        );
    }

    #[test]
    fn accepts_domain_cookies_and_rejects_foreign_domains() {
        let mut jar = CookieJar::new();
        jar.set_from_response(
            &url("http://www.example.com/"),
            "a=1; Domain=.example.com",
            0,
        );
        assert!(
            jar.cookie_header(&url("http://api.example.com/"), 0)
                .is_some()
        );
        jar.set_from_response(&url("http://www.example.com/"), "b=2; Domain=evil.com", 0);
        assert_eq!(jar.len(), 1);
    }

    #[test]
    fn honours_secure_and_expiry() {
        let mut jar = CookieJar::new();
        jar.set_from_response(&url("https://example.com/"), "s=1; Secure; Max-Age=10", 100);
        assert_eq!(jar.cookie_header(&url("http://example.com/"), 100), None);
        assert!(
            jar.cookie_header(&url("https://example.com/"), 105)
                .is_some()
        );
        assert_eq!(jar.cookie_header(&url("https://example.com/"), 111), None);
        jar.remove_expired(111);
        assert!(jar.is_empty());
    }

    #[test]
    fn replaces_cookies_with_the_same_identity() {
        let mut jar = CookieJar::new();
        let page = url("http://example.com/a/page");
        jar.set_from_response(&page, "id=1; Path=/a", 0);
        jar.set_from_response(&page, "id=2; Path=/a", 0);
        assert_eq!(jar.len(), 1);
        assert_eq!(jar.cookie_header(&page, 0).as_deref(), Some("id=2"));
        jar.set_from_response(&page, "id=3; Path=/a; Max-Age=0", 0);
        assert!(jar.is_empty());
    }

    #[test]
    fn parses_expires_dates() {
        assert_eq!(
            parse_expires("Wed, 21 Oct 2015 07:28:00 GMT"),
            Some(1_445_412_480)
        );
        assert_eq!(parse_expires("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(parse_expires("garbage"), None);
    }

    #[test]
    fn persists_and_reloads() {
        let path = temp_path();
        let mut jar = CookieJar::new();
        jar.set_from_response(
            &url("http://example.com/a/b"),
            "name=va\\lue; Path=/a; HttpOnly",
            500,
        );
        jar.set_from_response(&url("https://example.com/"), "s=1; Secure", 0);
        jar.save(&path).unwrap();
        let loaded = CookieJar::load(&path).unwrap();
        assert_eq!(loaded, jar);
        fs::remove_file(&path).ok();
    }
}
