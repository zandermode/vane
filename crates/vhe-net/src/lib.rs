//! Vantheor Web Engine network stack (Phase 5, in progress).
//!
//! A zero-dependency HTTP/1.1 client with its own URL parser. TLS, HTTP/2 and
//! an asynchronous connection pool are not implemented yet; requests therefore
//! only support the `http` scheme. See `COMPATIBILITY.md`.

pub mod client;
pub mod http;
pub mod url;

pub use client::{Client, ClientConfig, HttpResponse, NetError};
pub use http::{Headers, HttpError, Request, Response};
pub use url::{Url, UrlError};
