//! Binary request/response protocol used between the browser process and the
//! sandboxed renderer processes.
//!
//! The parent sends an HTML document plus stylesheet and a viewport, the child
//! renders it and replies with a BGRA frame. All integers are little-endian and
//! every length is bounded so a hostile peer cannot force unbounded allocation.
//!
//! Request layout:
//!   magic(4) `VHQ1` | op(1) | width(4) | height(4) | css_len(4) | html_len(4) | css | html
//!   op 1 = render, op 2 = shutdown (no payload)
//!
//! Response layout:
//!   magic(4) `VHR1` | status(1) | width(4) | height(4) | len(4) | payload
//!   status 0 = frame (BGRA payload), status 1 = error (UTF-8 message payload)

use std::io::{self, Read, Write};

pub const REQUEST_MAGIC: [u8; 4] = *b"VHQ1";
pub const RESPONSE_MAGIC: [u8; 4] = *b"VHR1";
pub const OP_RENDER: u8 = 1;
pub const OP_SHUTDOWN: u8 = 2;
pub const STATUS_FRAME: u8 = 0;
pub const STATUS_ERROR: u8 = 1;

/// Largest HTML document accepted from the parent.
pub const MAX_HTML_BYTES: usize = 8 * 1024 * 1024;
/// Largest stylesheet accepted from the parent.
pub const MAX_CSS_BYTES: usize = 8 * 1024 * 1024;
/// Largest BGRA frame accepted from a renderer (32 Mi pixels x 4 bytes).
pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024 * 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Render {
        width: u32,
        height: u32,
        html: String,
        css: String,
    },
    Shutdown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Response {
    Frame(Frame),
    Error(String),
}

#[derive(Debug)]
pub enum ProtocolError {
    Io(io::Error),
    Malformed(&'static str),
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProtocolError::Io(error) => write!(formatter, "renderer protocol io error: {error}"),
            ProtocolError::Malformed(message) => {
                write!(formatter, "malformed renderer protocol message: {message}")
            }
        }
    }
}

impl std::error::Error for ProtocolError {}

impl From<io::Error> for ProtocolError {
    fn from(error: io::Error) -> Self {
        ProtocolError::Io(error)
    }
}

fn put_u32(buffer: &mut Vec<u8>, value: u32) {
    buffer.extend_from_slice(&value.to_le_bytes());
}

fn take_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

/// Writes one request and flushes it.
pub fn write_request(writer: &mut impl Write, request: &Request) -> Result<(), ProtocolError> {
    let mut buffer = Vec::new();
    buffer.extend_from_slice(&REQUEST_MAGIC);
    match request {
        Request::Shutdown => {
            buffer.push(OP_SHUTDOWN);
        }
        Request::Render {
            width,
            height,
            html,
            css,
        } => {
            if html.len() > MAX_HTML_BYTES || css.len() > MAX_CSS_BYTES {
                return Err(ProtocolError::Malformed(
                    "request payload exceeds the budget",
                ));
            }
            buffer.push(OP_RENDER);
            put_u32(&mut buffer, *width);
            put_u32(&mut buffer, *height);
            put_u32(&mut buffer, css.len() as u32);
            put_u32(&mut buffer, html.len() as u32);
            buffer.extend_from_slice(css.as_bytes());
            buffer.extend_from_slice(html.as_bytes());
        }
    }
    writer.write_all(&buffer)?;
    writer.flush()?;
    Ok(())
}

/// Reads one request. Returns `Ok(None)` when the peer closed cleanly.
pub fn read_request(reader: &mut impl Read) -> Result<Option<Request>, ProtocolError> {
    let mut magic = [0u8; 4];
    match reader.read(&mut magic[..1])? {
        0 => return Ok(None),
        1 => {
            reader.read_exact(&mut magic[1..])?;
        }
        _ => unreachable!("read of one byte returns at most one byte"),
    }
    if magic != REQUEST_MAGIC {
        return Err(ProtocolError::Malformed("bad request magic"));
    }
    let mut op = [0u8; 1];
    reader.read_exact(&mut op)?;
    match op[0] {
        OP_SHUTDOWN => Ok(Some(Request::Shutdown)),
        OP_RENDER => {
            let mut header = [0u8; 16];
            reader.read_exact(&mut header)?;
            let width = take_u32(&header, 0);
            let height = take_u32(&header, 4);
            let css_len = take_u32(&header, 8) as usize;
            let html_len = take_u32(&header, 12) as usize;
            if css_len > MAX_CSS_BYTES || html_len > MAX_HTML_BYTES {
                return Err(ProtocolError::Malformed(
                    "request payload exceeds the budget",
                ));
            }
            let mut css = vec![0u8; css_len];
            let mut html = vec![0u8; html_len];
            reader.read_exact(&mut css)?;
            reader.read_exact(&mut html)?;
            Ok(Some(Request::Render {
                width,
                height,
                html: String::from_utf8(html)
                    .map_err(|_| ProtocolError::Malformed("html is not UTF-8"))?,
                css: String::from_utf8(css)
                    .map_err(|_| ProtocolError::Malformed("css is not UTF-8"))?,
            }))
        }
        _ => Err(ProtocolError::Malformed("unknown request opcode")),
    }
}

/// Writes one response and flushes it.
pub fn write_response(writer: &mut impl Write, response: &Response) -> Result<(), ProtocolError> {
    let mut buffer = Vec::new();
    buffer.extend_from_slice(&RESPONSE_MAGIC);
    match response {
        Response::Frame(frame) => {
            if frame.bgra.len() > MAX_FRAME_BYTES {
                return Err(ProtocolError::Malformed("frame exceeds the budget"));
            }
            buffer.push(STATUS_FRAME);
            put_u32(&mut buffer, frame.width);
            put_u32(&mut buffer, frame.height);
            put_u32(&mut buffer, frame.bgra.len() as u32);
            buffer.extend_from_slice(&frame.bgra);
        }
        Response::Error(message) => {
            let bytes = message.as_bytes();
            if bytes.len() > MAX_HTML_BYTES {
                return Err(ProtocolError::Malformed("error message exceeds the budget"));
            }
            buffer.push(STATUS_ERROR);
            put_u32(&mut buffer, 0);
            put_u32(&mut buffer, 0);
            put_u32(&mut buffer, bytes.len() as u32);
            buffer.extend_from_slice(bytes);
        }
    }
    writer.write_all(&buffer)?;
    writer.flush()?;
    Ok(())
}

/// Reads one response. Returns `Ok(None)` when the peer closed cleanly.
pub fn read_response(reader: &mut impl Read) -> Result<Option<Response>, ProtocolError> {
    let mut header = [0u8; 17];
    match reader.read(&mut header[..1])? {
        0 => return Ok(None),
        1 => {
            reader.read_exact(&mut header[1..])?;
        }
        _ => unreachable!("read of one byte returns at most one byte"),
    }
    if header[..4] != RESPONSE_MAGIC {
        return Err(ProtocolError::Malformed("bad response magic"));
    }
    let status = header[4];
    let width = take_u32(&header, 5);
    let height = take_u32(&header, 9);
    let len = take_u32(&header, 13) as usize;
    if status == STATUS_FRAME {
        if len > MAX_FRAME_BYTES {
            return Err(ProtocolError::Malformed("frame exceeds the budget"));
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(ProtocolError::Malformed("frame dimensions overflow"))?;
        if expected != len {
            return Err(ProtocolError::Malformed(
                "frame length does not match dimensions",
            ));
        }
        let mut bgra = vec![0u8; len];
        reader.read_exact(&mut bgra)?;
        return Ok(Some(Response::Frame(Frame {
            width,
            height,
            bgra,
        })));
    }
    if status != STATUS_ERROR {
        return Err(ProtocolError::Malformed("unknown response status"));
    }
    if len > MAX_HTML_BYTES {
        return Err(ProtocolError::Malformed("error message exceeds the budget"));
    }
    let mut message = vec![0u8; len];
    reader.read_exact(&mut message)?;
    Ok(Some(Response::Error(String::from_utf8(message).map_err(
        |_| ProtocolError::Malformed("error is not UTF-8"),
    )?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn render_requests_round_trip() {
        let request = Request::Render {
            width: 800,
            height: 600,
            html: "<p>hi</p>".to_owned(),
            css: "p{color:red}".to_owned(),
        };
        let mut buffer = Vec::new();
        write_request(&mut buffer, &request).unwrap();
        let decoded = read_request(&mut Cursor::new(buffer)).unwrap().unwrap();
        assert_eq!(decoded, request);
    }

    #[test]
    fn shutdown_round_trips_and_eof_is_reported() {
        let mut buffer = Vec::new();
        write_request(&mut buffer, &Request::Shutdown).unwrap();
        let mut cursor = Cursor::new(buffer);
        assert_eq!(read_request(&mut cursor).unwrap(), Some(Request::Shutdown));
        assert_eq!(read_request(&mut cursor).unwrap(), None);
    }

    #[test]
    fn frames_round_trip() {
        let response = Response::Frame(Frame {
            width: 2,
            height: 1,
            bgra: vec![1, 2, 3, 255, 4, 5, 6, 255],
        });
        let mut buffer = Vec::new();
        write_response(&mut buffer, &response).unwrap();
        let decoded = read_response(&mut Cursor::new(buffer)).unwrap().unwrap();
        assert_eq!(decoded, response);
    }

    #[test]
    fn errors_round_trip() {
        let response = Response::Error("boom".to_owned());
        let mut buffer = Vec::new();
        write_response(&mut buffer, &response).unwrap();
        let decoded = read_response(&mut Cursor::new(buffer)).unwrap().unwrap();
        assert_eq!(decoded, response);
    }

    #[test]
    fn malformed_magic_and_lengths_are_rejected() {
        let mut buffer = Vec::new();
        write_request(
            &mut buffer,
            &Request::Render {
                width: 1,
                height: 1,
                html: "x".to_owned(),
                css: String::new(),
            },
        )
        .unwrap();
        buffer[0] = b'X';
        assert!(read_request(&mut Cursor::new(buffer.clone())).is_err());

        let mut header = Vec::new();
        header.extend_from_slice(&REQUEST_MAGIC);
        header.push(OP_RENDER);
        put_u32(&mut header, 1);
        put_u32(&mut header, 1);
        put_u32(&mut header, u32::MAX);
        put_u32(&mut header, 0);
        assert!(read_request(&mut Cursor::new(header)).is_err());
    }
}
