//! Synchronous HTTP/1.1 client over a real `TcpStream`.
//!
//! TLS and HTTP/2 are not implemented. Requests to `https` URLs fail fast with
//! [`NetError::TlsUnsupported`] instead of silently downgrading.

use std::fmt;
use std::io::{BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use crate::http::{Headers, HttpError, Limits, Request, Response};
use crate::url::{Url, UrlError, default_port};

/// Client tunables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientConfig {
    pub timeout: Option<Duration>,
    pub max_redirects: usize,
    pub limits: Limits,
    pub user_agent: String,
}

impl Default for ClientConfig {
    fn default() -> Self {
        ClientConfig {
            timeout: Some(Duration::from_secs(30)),
            max_redirects: 10,
            limits: Limits::default(),
            user_agent: "VantheorBrowser/0.1".to_owned(),
        }
    }
}

/// Network-level failures surfaced by [`Client`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    Url(UrlError),
    Http(HttpError),
    UnsupportedScheme(String),
    TlsUnsupported,
    Connect(String),
    Io(String),
    TooManyRedirects,
    MissingLocation,
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NetError::Url(error) => write!(f, "invalid URL: {error}"),
            NetError::Http(error) => write!(f, "HTTP error: {error}"),
            NetError::UnsupportedScheme(scheme) => write!(f, "unsupported URL scheme '{scheme}'"),
            NetError::TlsUnsupported => write!(f, "HTTPS/TLS is not implemented yet"),
            NetError::Connect(message) => write!(f, "cannot connect: {message}"),
            NetError::Io(message) => write!(f, "I/O error: {message}"),
            NetError::TooManyRedirects => write!(f, "too many redirects"),
            NetError::MissingLocation => {
                write!(f, "redirect response is missing a Location header")
            }
        }
    }
}

impl std::error::Error for NetError {}

impl From<UrlError> for NetError {
    fn from(error: UrlError) -> Self {
        NetError::Url(error)
    }
}

impl From<HttpError> for NetError {
    fn from(error: HttpError) -> Self {
        NetError::Http(error)
    }
}

/// A completed response together with the URL that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub url: Url,
    pub status: u16,
    pub headers: Headers,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Blocking HTTP/1.1 client.
#[derive(Debug, Clone, Default)]
pub struct Client {
    config: ClientConfig,
}

impl Client {
    pub fn new(config: ClientConfig) -> Self {
        Client { config }
    }

    pub fn with_defaults() -> Self {
        Client::default()
    }

    /// Fetch a URL with `GET`, following redirects.
    pub fn get(&self, url: &str) -> Result<HttpResponse, NetError> {
        let url = Url::parse(url)?;
        self.request(&Request::get(url))
    }

    /// Execute a request, following redirects.
    pub fn request(&self, request: &Request) -> Result<HttpResponse, NetError> {
        let mut current = request.clone();
        let mut redirects = 0;
        loop {
            let response = self.execute(&current)?;
            if !is_redirect(response.status) {
                return Ok(HttpResponse {
                    url: current.url,
                    status: response.status,
                    headers: response.headers,
                    body: response.body,
                });
            }
            if redirects >= self.config.max_redirects {
                return Err(NetError::TooManyRedirects);
            }
            let location = response
                .headers
                .get("location")
                .ok_or(NetError::MissingLocation)?
                .to_owned();
            let next = current.url.resolve(&location)?;
            let was_head = current.method.eq_ignore_ascii_case("HEAD");
            let was_post = current.method.eq_ignore_ascii_case("POST");
            let keep_body = matches!(response.status, 307 | 308);
            let method = if (response.status == 303 && !was_head)
                || (matches!(response.status, 301 | 302) && was_post)
            {
                "GET".to_owned()
            } else {
                current.method.clone()
            };
            let mut next_request = Request::new(method, next);
            next_request.headers = current.headers.clone();
            if keep_body {
                next_request.body = current.body.clone();
            } else {
                next_request.headers.remove("content-length");
                next_request.headers.remove("content-type");
            }
            current = next_request;
            redirects += 1;
        }
    }

    fn execute(&self, request: &Request) -> Result<Response, NetError> {
        let url = &request.url;
        match url.scheme.as_str() {
            "http" => {}
            "https" => return Err(NetError::TlsUnsupported),
            other => return Err(NetError::UnsupportedScheme(other.to_owned())),
        }
        let host = url
            .host
            .as_deref()
            .ok_or(NetError::Url(UrlError::MissingHost))?;
        let port = url.port.or_else(|| default_port(&url.scheme)).unwrap_or(80);

        let mut prepared = request.clone();
        if !prepared.headers.contains("host") {
            prepared.headers.insert("host", url.host_header());
        }
        if !prepared.headers.contains("user-agent") {
            prepared
                .headers
                .insert("user-agent", self.config.user_agent.clone());
        }
        if !prepared.headers.contains("accept") {
            prepared.headers.insert("accept", "*/*");
        }
        prepared.headers.insert("connection", "close");
        let payload = prepared.serialize()?;

        let address = format!("{host}:{port}");
        let mut stream = connect(&address, self.config.timeout)?;
        if let Some(timeout) = self.config.timeout {
            stream
                .set_read_timeout(Some(timeout))
                .map_err(|error| NetError::Io(error.to_string()))?;
            stream
                .set_write_timeout(Some(timeout))
                .map_err(|error| NetError::Io(error.to_string()))?;
        }
        let reader_stream = stream
            .try_clone()
            .map_err(|error| NetError::Io(error.to_string()))?;
        let mut reader = BufReader::new(reader_stream);

        stream
            .write_all(&payload)
            .map_err(|error| NetError::Io(error.to_string()))?;
        stream
            .flush()
            .map_err(|error| NetError::Io(error.to_string()))?;

        Response::read(&mut reader, &prepared.method, &self.config.limits).map_err(NetError::Http)
    }
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn connect(address: &str, timeout: Option<Duration>) -> Result<TcpStream, NetError> {
    let addresses = address
        .to_socket_addrs()
        .map_err(|error| NetError::Connect(error.to_string()))?;
    let mut last_error = None;
    for address in addresses {
        let result = match timeout {
            Some(timeout) => TcpStream::connect_timeout(&address, timeout),
            None => TcpStream::connect(address),
        };
        match result {
            Ok(stream) => return Ok(stream),
            Err(error) => last_error = Some(error),
        }
    }
    Err(NetError::Connect(match last_error {
        Some(error) => error.to_string(),
        None => format!("no addresses for {address}"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;
    use std::thread;

    /// Serve the given responses in order, returning the base URL and the
    /// captured request heads.
    fn serve(responses: Vec<Vec<u8>>) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut requests = Vec::new();
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                loop {
                    let read = stream.read(&mut byte).unwrap();
                    if read == 0 {
                        break;
                    }
                    head.push(byte[0]);
                    if head.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                stream.write_all(&response).unwrap();
                stream.flush().unwrap();
                requests.push(String::from_utf8_lossy(&head).into_owned());
            }
            requests
        });
        (format!("http://{address}"), handle)
    }

    fn client() -> Client {
        Client::new(ClientConfig {
            timeout: Some(Duration::from_secs(5)),
            ..ClientConfig::default()
        })
    }

    #[test]
    fn fetches_content_length_response() {
        let (base, server) = serve(vec![
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\n\r\nhello"
                .to_vec(),
        ]);
        let response = client().get(&format!("{base}/index.html")).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.text(), "hello");
        assert_eq!(response.url.path, "/index.html");
        let requests = server.join().unwrap();
        assert!(requests[0].starts_with("GET /index.html HTTP/1.1\r\n"));
        assert!(requests[0].contains("host: 127.0.0.1"));
        assert!(requests[0].contains("connection: close"));
    }

    #[test]
    fn follows_relative_redirects() {
        let (base, server) = serve(vec![
            b"HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 0\r\n\r\n".to_vec(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\ndone".to_vec(),
        ]);
        let response = client().get(&format!("{base}/start")).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, b"done");
        assert_eq!(response.url.path, "/final");
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[1].starts_with("GET /final HTTP/1.1\r\n"));
    }

    #[test]
    fn rejects_redirect_loops() {
        let mut responses = Vec::new();
        for _ in 0..3 {
            responses.push(
                b"HTTP/1.1 302 Found\r\nLocation: /loop\r\nContent-Length: 0\r\n\r\n".to_vec(),
            );
        }
        let (base, server) = serve(responses);
        let client = Client::new(ClientConfig {
            max_redirects: 2,
            ..ClientConfig::default()
        });
        let error = client.get(&format!("{base}/loop")).unwrap_err();
        assert_eq!(error, NetError::TooManyRedirects);
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 3);
    }

    #[test]
    fn applies_post_to_get_semantics() {
        let (base, server) = serve(vec![
            b"HTTP/1.1 303 See Other\r\nLocation: /done\r\nContent-Length: 0\r\n\r\n".to_vec(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec(),
        ]);
        let url = Url::parse(&format!("{base}/submit")).unwrap();
        let request = Request::new("POST", url)
            .header("content-type", "text/plain")
            .body("payload");
        let response = client().request(&request).unwrap();
        assert_eq!(response.status, 200);
        let requests = server.join().unwrap();
        assert!(requests[1].starts_with("GET /done HTTP/1.1\r\n"));
        assert!(!requests[1].contains("content-length"));
        assert!(!requests[1].contains("content-type"));
    }

    #[test]
    fn preserves_body_for_307_redirects() {
        let (base, server) = serve(vec![
            b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /next\r\nContent-Length: 0\r\n\r\n"
                .to_vec(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec(),
        ]);
        let url = Url::parse(&format!("{base}/post")).unwrap();
        let request = Request::new("POST", url)
            .header("content-type", "text/plain")
            .body("payload");
        client().request(&request).unwrap();
        let requests = server.join().unwrap();
        assert!(requests[1].starts_with("POST /next HTTP/1.1\r\n"));
        assert!(requests[1].contains("content-length: 7"));
    }

    #[test]
    fn reads_chunked_bodies_from_the_wire() {
        let (base, server) = serve(vec![
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n"
                .to_vec(),
        ]);
        let response = client().get(&format!("{base}/chunked")).unwrap();
        assert_eq!(response.body, b"hello");
        server.join().unwrap();
    }

    #[test]
    fn rejects_unsupported_schemes() {
        assert_eq!(
            client().get("https://example.com/").unwrap_err(),
            NetError::TlsUnsupported
        );
        assert_eq!(
            client().get("ftp://example.com/").unwrap_err(),
            NetError::UnsupportedScheme("ftp".to_owned())
        );
        assert!(matches!(
            client().get("not a url").unwrap_err(),
            NetError::Url(_)
        ));
    }
}
