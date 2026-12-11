//! HTTP/1.1 message types, request serialization and response framing.

use std::fmt;
use std::io::BufRead;

use crate::url::Url;

/// Limits that bound how much a peer may make us allocate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    pub max_header_bytes: usize,
    pub max_headers: usize,
    pub max_body_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_header_bytes: 64 * 1024,
            max_headers: 256,
            max_body_bytes: 32 * 1024 * 1024,
        }
    }
}

/// Errors raised while serializing requests or framing responses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    Io(String),
    Incomplete(String),
    InvalidStatusLine(String),
    InvalidStatusCode(String),
    InvalidHeader(String),
    InvalidChunkSize(String),
    UnsupportedTransferEncoding(String),
    UnsupportedStatus(u16),
    TooLarge(String),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpError::Io(message) => write!(f, "I/O error: {message}"),
            HttpError::Incomplete(message) => write!(f, "incomplete HTTP message: {message}"),
            HttpError::InvalidStatusLine(line) => write!(f, "invalid HTTP status line '{line}'"),
            HttpError::InvalidStatusCode(code) => write!(f, "invalid HTTP status code '{code}'"),
            HttpError::InvalidHeader(header) => write!(f, "invalid HTTP header '{header}'"),
            HttpError::InvalidChunkSize(size) => write!(f, "invalid chunk size '{size}'"),
            HttpError::UnsupportedTransferEncoding(encoding) => {
                write!(f, "unsupported transfer encoding '{encoding}'")
            }
            HttpError::UnsupportedStatus(status) => write!(f, "unsupported HTTP status {status}"),
            HttpError::TooLarge(what) => write!(f, "HTTP message too large: {what}"),
        }
    }
}

impl std::error::Error for HttpError {}

/// Case-insensitive HTTP header collection that preserves insertion order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Headers {
    entries: Vec<(String, String)>,
}

impl Headers {
    pub fn new() -> Self {
        Headers::default()
    }

    /// Insert a header, replacing any existing value with the same name.
    pub fn insert(&mut self, name: &str, value: impl Into<String>) {
        let name = name.to_ascii_lowercase();
        let value = value.into();
        if let Some(entry) = self.entries.iter_mut().find(|(key, _)| *key == name) {
            entry.1 = value;
        } else {
            self.entries.push((name, value));
        }
    }

    /// Append a header without replacing an existing value.
    pub fn append(&mut self, name: &str, value: impl Into<String>) {
        self.entries.push((name.to_ascii_lowercase(), value.into()));
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.entries
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.as_str())
    }

    /// Iterate every value for `name`, in insertion order.
    pub fn get_all<'a>(&'a self, name: &str) -> impl Iterator<Item = &'a str> + 'a {
        let name = name.to_ascii_lowercase();
        self.entries
            .iter()
            .filter(move |(key, _)| *key == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn remove(&mut self, name: &str) {
        let name = name.to_ascii_lowercase();
        self.entries.retain(|(key, _)| *key != name);
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// An outgoing HTTP/1.1 request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub url: Url,
    pub headers: Headers,
    pub body: Vec<u8>,
}

impl Request {
    pub fn new(method: impl Into<String>, url: Url) -> Self {
        Request {
            method: method.into(),
            url,
            headers: Headers::new(),
            body: Vec::new(),
        }
    }

    pub fn get(url: Url) -> Self {
        Request::new("GET", url)
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.insert(name, value);
        self
    }

    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    /// Serialize to the wire format. Adds `Host` and `Content-Length` when the
    /// caller did not provide them.
    pub fn serialize(&self) -> Result<Vec<u8>, HttpError> {
        if !is_valid_token(&self.method) {
            return Err(HttpError::InvalidStatusLine(self.method.clone()));
        }
        let mut output = Vec::new();
        output.extend_from_slice(self.method.as_bytes());
        output.push(b' ');
        output.extend_from_slice(self.url.request_target().as_bytes());
        output.extend_from_slice(b" HTTP/1.1\r\n");

        let mut headers = self.headers.clone();
        if !headers.contains("host") {
            headers.insert("host", self.url.host_header());
        }
        if !self.body.is_empty() && !headers.contains("content-length") {
            headers.insert("content-length", self.body.len().to_string());
        }
        for (name, value) in headers.iter() {
            if !is_valid_token(name) {
                return Err(HttpError::InvalidHeader(name.to_owned()));
            }
            if value.contains(['\r', '\n']) {
                return Err(HttpError::InvalidHeader(format!("{name}: {value}")));
            }
            output.extend_from_slice(name.as_bytes());
            output.extend_from_slice(b": ");
            output.extend_from_slice(value.as_bytes());
            output.extend_from_slice(b"\r\n");
        }
        output.extend_from_slice(b"\r\n");
        output.extend_from_slice(&self.body);
        Ok(output)
    }
}

/// A parsed HTTP/1.1 response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub version: String,
    pub status: u16,
    pub reason: String,
    pub headers: Headers,
    pub body: Vec<u8>,
}

impl Response {
    /// Read one response from `reader`. Informational (1xx) responses are
    /// skipped. Body framing honours `HEAD`, 204/304, `Transfer-Encoding:
    /// chunked`, `Content-Length` and read-until-close.
    pub fn read<R: BufRead>(
        reader: &mut R,
        request_method: &str,
        limits: &Limits,
    ) -> Result<Response, HttpError> {
        for _ in 0..16 {
            let status_line = read_line(reader, limits.max_header_bytes)?;
            if status_line.is_empty() {
                return Err(HttpError::Incomplete(
                    "connection closed before status line".to_owned(),
                ));
            }
            let (version, status, reason) = parse_status_line(&status_line)?;
            let headers = read_headers(reader, limits)?;

            if (100..200).contains(&status) {
                if status == 101 {
                    return Err(HttpError::UnsupportedStatus(status));
                }
                continue;
            }

            let body = read_body(reader, request_method, status, &headers, limits)?;
            return Ok(Response {
                version,
                status,
                reason,
                headers,
                body,
            });
        }
        Err(HttpError::Incomplete(
            "too many informational responses".to_owned(),
        ))
    }
}

fn parse_status_line(line: &str) -> Result<(String, u16, String), HttpError> {
    let mut parts = line.splitn(3, ' ');
    let version = parts.next().unwrap_or("");
    let code = parts.next().unwrap_or("");
    let reason = parts.next().unwrap_or("").to_owned();
    if !version.starts_with("HTTP/") {
        return Err(HttpError::InvalidStatusLine(line.to_owned()));
    }
    let status: u16 = code
        .parse()
        .map_err(|_| HttpError::InvalidStatusCode(code.to_owned()))?;
    Ok((version.to_owned(), status, reason))
}

fn read_headers<R: BufRead>(reader: &mut R, limits: &Limits) -> Result<Headers, HttpError> {
    let mut headers = Headers::new();
    let mut consumed = 0;
    loop {
        let line = read_line(reader, limits.max_header_bytes)?;
        if line.is_empty() {
            break;
        }
        consumed += line.len() + 2;
        if consumed > limits.max_header_bytes {
            return Err(HttpError::TooLarge("header block".to_owned()));
        }
        if headers.len() >= limits.max_headers {
            return Err(HttpError::TooLarge("header count".to_owned()));
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| HttpError::InvalidHeader(line.clone()))?;
        if !is_valid_token(name.trim()) {
            return Err(HttpError::InvalidHeader(line));
        }
        headers.append(name.trim(), value.trim());
    }
    Ok(headers)
}

fn read_body<R: BufRead>(
    reader: &mut R,
    method: &str,
    status: u16,
    headers: &Headers,
    limits: &Limits,
) -> Result<Vec<u8>, HttpError> {
    if method.eq_ignore_ascii_case("HEAD") || status == 204 || status == 304 {
        return Ok(Vec::new());
    }
    if let Some(encoding) = headers.get("transfer-encoding") {
        let last = encoding
            .split(',')
            .map(str::trim)
            .rfind(|token| !token.is_empty())
            .unwrap_or("");
        if last.eq_ignore_ascii_case("chunked") {
            return read_chunked(reader, limits);
        }
        if !last.eq_ignore_ascii_case("identity") {
            return Err(HttpError::UnsupportedTransferEncoding(encoding.to_owned()));
        }
    }
    if let Some(length) = headers.get("content-length") {
        let length: usize = length
            .trim()
            .parse()
            .map_err(|_| HttpError::InvalidHeader(format!("content-length: {length}")))?;
        if length > limits.max_body_bytes {
            return Err(HttpError::TooLarge("content-length".to_owned()));
        }
        let mut body = vec![0u8; length];
        reader
            .read_exact(&mut body)
            .map_err(|error| HttpError::Io(error.to_string()))?;
        return Ok(body);
    }
    let mut body = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let read = reader
            .read(&mut chunk)
            .map_err(|error| HttpError::Io(error.to_string()))?;
        if read == 0 {
            break;
        }
        if body.len() + read > limits.max_body_bytes {
            return Err(HttpError::TooLarge("body".to_owned()));
        }
        body.extend_from_slice(&chunk[..read]);
    }
    Ok(body)
}

fn read_chunked<R: BufRead>(reader: &mut R, limits: &Limits) -> Result<Vec<u8>, HttpError> {
    let mut body = Vec::new();
    loop {
        let line = read_line(reader, 1024)?;
        let size_text = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| HttpError::InvalidChunkSize(size_text.to_owned()))?;
        if size == 0 {
            // Consume optional trailers until the terminating blank line.
            loop {
                let trailer = read_line(reader, limits.max_header_bytes)?;
                if trailer.is_empty() {
                    break;
                }
            }
            break;
        }
        if body.len() + size > limits.max_body_bytes {
            return Err(HttpError::TooLarge("chunked body".to_owned()));
        }
        let mut chunk = vec![0u8; size];
        reader
            .read_exact(&mut chunk)
            .map_err(|error| HttpError::Io(error.to_string()))?;
        body.extend_from_slice(&chunk);
        // Each chunk is terminated by CRLF.
        let terminator = read_line(reader, 2)?;
        if !terminator.is_empty() {
            return Err(HttpError::InvalidChunkSize(terminator));
        }
    }
    Ok(body)
}

/// Read a CRLF-terminated line, stripping the line terminator. Returns an empty
/// string on EOF or for a blank line.
fn read_line<R: BufRead>(reader: &mut R, limit: usize) -> Result<String, HttpError> {
    let mut line = Vec::new();
    let mut total = 0;
    let mut byte = [0u8; 1];
    loop {
        let read = reader
            .read(&mut byte)
            .map_err(|error| HttpError::Io(error.to_string()))?;
        if read == 0 {
            break;
        }
        total += 1;
        if total > limit {
            return Err(HttpError::TooLarge("line".to_owned()));
        }
        if byte[0] == b'\n' {
            break;
        }
        if byte[0] != b'\r' {
            line.push(byte[0]);
        }
    }
    String::from_utf8(line).map_err(|error| HttpError::InvalidHeader(error.to_string()))
}

fn is_valid_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn response_bytes(text: &str) -> Vec<u8> {
        text.as_bytes().to_vec()
    }

    #[test]
    fn headers_are_case_insensitive_and_replace() {
        let mut headers = Headers::new();
        headers.insert("Content-Type", "text/html");
        headers.insert("ACCEPT", "*/*");
        assert_eq!(headers.get("content-type"), Some("text/html"));
        assert_eq!(headers.get("Accept"), Some("*/*"));
        headers.insert("content-type", "text/plain");
        assert_eq!(headers.get("CONTENT-TYPE"), Some("text/plain"));
        assert_eq!(headers.len(), 2);
        headers.append("set-cookie", "a=1");
        headers.append("Set-Cookie", "b=2");
        let cookies: Vec<&str> = headers
            .iter()
            .filter(|(name, _)| *name == "set-cookie")
            .map(|(_, value)| value)
            .collect();
        assert_eq!(cookies, ["a=1", "b=2"]);
        headers.remove("accept");
        assert!(!headers.contains("accept"));
    }

    #[test]
    fn request_serialization_adds_host_and_length() {
        let url = Url::parse("http://example.com/a?b=1").unwrap();
        let request = Request::new("POST", url)
            .header("content-type", "text/plain")
            .body("hello");
        let wire = String::from_utf8(request.serialize().unwrap()).unwrap();
        assert!(wire.starts_with("POST /a?b=1 HTTP/1.1\r\n"));
        assert!(wire.contains("host: example.com\r\n"));
        assert!(wire.contains("content-length: 5\r\n"));
        assert!(wire.ends_with("\r\n\r\nhello"));
    }

    #[test]
    fn request_serialization_rejects_injection() {
        let url = Url::parse("http://example.com/").unwrap();
        let request = Request::get(url).header("x-test", "a\r\nInjected: yes");
        assert!(request.serialize().is_err());
    }

    #[test]
    fn reads_content_length_response() {
        let mut bytes = response_bytes("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
        let response = Response::read(
            &mut Cursor::new(bytes.as_mut_slice()),
            "GET",
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.reason, "OK");
        assert_eq!(response.body, b"hello");
    }

    #[test]
    fn reads_chunked_response_with_trailer() {
        let mut bytes = response_bytes(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
             5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\nX-Trailer: 1\r\n\r\n",
        );
        let response = Response::read(
            &mut Cursor::new(bytes.as_mut_slice()),
            "GET",
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(response.body, b"hello world");
    }

    #[test]
    fn skips_informational_responses() {
        let mut bytes = response_bytes(
            "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok",
        );
        let response = Response::read(
            &mut Cursor::new(bytes.as_mut_slice()),
            "GET",
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, b"ok");
    }

    #[test]
    fn head_and_no_content_have_empty_bodies() {
        let mut head = response_bytes("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n");
        let response = Response::read(
            &mut Cursor::new(head.as_mut_slice()),
            "HEAD",
            &Limits::default(),
        )
        .unwrap();
        assert!(response.body.is_empty());

        let mut no_content = response_bytes("HTTP/1.1 204 No Content\r\n\r\n");
        let response = Response::read(
            &mut Cursor::new(no_content.as_mut_slice()),
            "GET",
            &Limits::default(),
        )
        .unwrap();
        assert!(response.body.is_empty());
    }

    #[test]
    fn reads_body_until_close() {
        let mut bytes = response_bytes("HTTP/1.1 200 OK\r\n\r\nuntil close");
        let response = Response::read(
            &mut Cursor::new(bytes.as_mut_slice()),
            "GET",
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(response.body, b"until close");
    }

    #[test]
    fn enforces_limits_and_rejects_malformed_messages() {
        let limits = Limits {
            max_header_bytes: 32,
            max_headers: 1,
            max_body_bytes: 4,
        };
        let mut long = response_bytes(
            "HTTP/1.1 200 OK\r\nX-A: 0123456789012345678901234567890123456789\r\n\r\n",
        );
        assert!(Response::read(&mut Cursor::new(long.as_mut_slice()), "GET", &limits).is_err());

        let mut big = response_bytes("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n0123456789");
        assert!(Response::read(&mut Cursor::new(big.as_mut_slice()), "GET", &limits).is_err());

        let mut bad = response_bytes("NOTHTTP 200 OK\r\n\r\n");
        assert!(
            Response::read(
                &mut Cursor::new(bad.as_mut_slice()),
                "GET",
                &Limits::default()
            )
            .is_err()
        );
    }
}
