//! A browser session that combines the HTTP client, cookie jar and HTTP cache.
//!
//! Redirects are followed inside [`Client`], so cookies from intermediate
//! redirect responses are not observed; only the final response's `Set-Cookie`
//! headers are applied. Persistent storage is opened explicitly by the caller.

use std::fmt;
use std::io;
use std::path::Path;

use vhe_net::{Client, Headers, HttpError, NetError, Request, Url, UrlError};

use crate::cache::{CacheEntry, HttpCache};
use crate::cookie::CookieJar;
use crate::storage::PersistentStorage;

/// A response produced by [`Session::fetch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionResponse {
    pub url: String,
    pub status: u16,
    pub headers: Headers,
    pub body: Vec<u8>,
    pub from_cache: bool,
}

impl SessionResponse {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Failures raised while fetching through a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    Url(UrlError),
    Net(NetError),
    UnexpectedNotModified,
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionError::Url(error) => write!(f, "invalid URL: {error}"),
            SessionError::Net(error) => write!(f, "network error: {error}"),
            SessionError::UnexpectedNotModified => {
                write!(f, "received 304 without a cached response")
            }
        }
    }
}

impl std::error::Error for SessionError {}

impl From<UrlError> for SessionError {
    fn from(error: UrlError) -> Self {
        SessionError::Url(error)
    }
}

impl From<NetError> for SessionError {
    fn from(error: NetError) -> Self {
        SessionError::Net(error)
    }
}

impl From<HttpError> for SessionError {
    fn from(error: HttpError) -> Self {
        SessionError::Net(NetError::Http(error))
    }
}

/// Cookie-aware, cache-aware HTTP session.
#[derive(Debug, Clone, Default)]
pub struct Session {
    client: Client,
    cookies: CookieJar,
    cache: HttpCache,
}

impl Session {
    pub fn new(client: Client) -> Self {
        Session {
            client,
            cookies: CookieJar::new(),
            cache: HttpCache::new(),
        }
    }

    pub fn with_defaults() -> Self {
        Session::default()
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn cookies(&self) -> &CookieJar {
        &self.cookies
    }

    pub fn cookies_mut(&mut self) -> &mut CookieJar {
        &mut self.cookies
    }

    pub fn cache(&self) -> &HttpCache {
        &self.cache
    }

    pub fn cache_mut(&mut self) -> &mut HttpCache {
        &mut self.cache
    }

    /// Open the persistent key-value area for `origin`.
    pub fn open_storage(&self, root: &Path, origin: &str) -> io::Result<PersistentStorage> {
        PersistentStorage::open(root, origin)
    }

    /// Fetch `url`, reusing a fresh cache entry, revalidating stale entries and
    /// applying `Set-Cookie` headers.
    pub fn fetch(&mut self, url: &str, now: u64) -> Result<SessionResponse, SessionError> {
        let parsed = Url::parse(url)?;
        let key = parsed.to_string();
        if let Some(entry) = self.cache.get(&key) {
            if entry.is_fresh(now) {
                return Ok(response_from_entry(entry, true));
            }
        }

        let mut request = Request::get(parsed.clone());
        if let Some(cookie) = self.cookies.cookie_header(&parsed, now) {
            request.headers.insert("cookie", cookie);
        }
        if let Some(entry) = self.cache.get(&key) {
            for (name, value) in entry.validators() {
                request.headers.insert(&name, value);
            }
        }

        let response = self.client.request(&request)?;
        if response.status == 304 {
            let headers = header_pairs(&response.headers);
            let Some(entry) = self.cache.get_mut(&key) else {
                return Err(SessionError::UnexpectedNotModified);
            };
            entry.revalidated(&headers, now);
            apply_set_cookies(&mut self.cookies, &parsed, &response.headers, now);
            return Ok(response_from_entry(entry, true));
        }

        apply_set_cookies(&mut self.cookies, &parsed, &response.headers, now);
        let headers = header_pairs(&response.headers);
        if let Some(entry) =
            CacheEntry::from_response(&key, response.status, &headers, &response.body, now)
        {
            self.cache.store(entry);
        }
        Ok(SessionResponse {
            url: response.url.to_string(),
            status: response.status,
            headers: response.headers,
            body: response.body,
            from_cache: false,
        })
    }
}

fn apply_set_cookies(jar: &mut CookieJar, url: &Url, headers: &Headers, now: u64) {
    for value in headers.get_all("set-cookie") {
        jar.set_from_response(url, value, now);
    }
}

fn header_pairs(headers: &Headers) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

fn response_from_entry(entry: &CacheEntry, from_cache: bool) -> SessionResponse {
    let mut headers = Headers::new();
    for (name, value) in &entry.headers {
        headers.append(name, value.clone());
    }
    SessionResponse {
        url: entry.url.clone(),
        status: entry.status,
        headers,
        body: entry.body.clone(),
        from_cache,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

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

    #[test]
    fn serves_fresh_entries_from_cache() {
        let (base, server) = serve(vec![
            b"HTTP/1.1 200 OK\r\nCache-Control: max-age=60\r\nContent-Length: 5\r\n\r\nhello"
                .to_vec(),
        ]);
        let mut session = Session::with_defaults();
        let url = format!("{base}/a");
        let first = session.fetch(&url, 100).unwrap();
        assert_eq!(first.body, b"hello");
        assert!(!first.from_cache);
        let second = session.fetch(&url, 120).unwrap();
        assert!(second.from_cache);
        assert_eq!(second.body, b"hello");
        assert_eq!(session.cache().len(), 1);
        server.join().unwrap();
    }

    #[test]
    fn stores_cookies_and_revalidates_stale_entries() {
        let (base, server) = serve(vec![
            b"HTTP/1.1 200 OK\r\nCache-Control: max-age=0\r\nETag: \"v1\"\r\nSet-Cookie: id=42; Path=/\r\nContent-Length: 4\r\n\r\nbody".to_vec(),
            b"HTTP/1.1 304 Not Modified\r\nCache-Control: max-age=60\r\n\r\n".to_vec(),
        ]);
        let mut session = Session::with_defaults();
        let url = format!("{base}/page");
        let first = session.fetch(&url, 0).unwrap();
        assert_eq!(first.body, b"body");
        assert_eq!(session.cookies().len(), 1);

        let second = session.fetch(&url, 10).unwrap();
        assert!(second.from_cache);
        assert_eq!(second.body, b"body");
        assert_eq!(session.cache().get(&url).unwrap().max_age, Some(60));

        let requests = server.join().unwrap();
        assert!(requests[1].contains("if-none-match: \"v1\""));
        assert!(requests[1].contains("cookie: id=42"));
    }
}
