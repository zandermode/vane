//! Vantheor Web Engine storage layer (Phase 6, in progress).
//!
//! Real, file-backed implementations of an RFC 6265 cookie jar, an HTTP cache
//! with Cache-Control/ETag/Last-Modified handling, and a per-origin persistent
//! key-value store. A full IndexedDB API (object stores, transactions, indexes)
//! is not implemented; [`PersistentStorage`] is only the KV substrate.

pub mod cache;
pub mod cookie;
pub mod session;
pub mod storage;
pub mod vfs;

pub use cache::{CacheEntry, HttpCache};
pub use cookie::{Cookie, CookieJar};
pub use session::{Session, SessionError, SessionResponse};
pub use storage::PersistentStorage;
pub use vfs::{FileBlockDevice, VfsError, VfsVolume, origin_file_name};

/// FNV-1a 64-bit hash used for stable, filesystem-safe names.
pub(crate) fn hash64(input: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in input {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub(crate) fn origin_directory(origin: &str) -> String {
    let mut sanitized = String::new();
    for ch in origin.chars().take(32) {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '.' {
            sanitized.push(ch);
        } else {
            sanitized.push('_');
        }
    }
    format!("{sanitized}-{:016x}", hash64(origin.as_bytes()))
}
