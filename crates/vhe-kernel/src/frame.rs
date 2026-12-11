//! BGRA frames and the Vantheor OS frame-fragment protocol.
//!
//! The browser process rasterises into an RGB888 canvas; this module converts
//! that into the BGRA scanout format the OS compositor consumes and splits a
//! frame into the exact fragment stream defined by
//! `vantheor-os/crates/compositor`: a start header, ordered chunk messages and
//! an end message carrying an FNV-1a checksum. One OS IPC message carries at
//! most 64 bytes, so every fragment stays within that bound.
//!
//! Start: `VHR1` | status(1, 0 = frame) | width(4) | height(4) | len(4) | window(2)
//! Chunk: `VHC1` | offset(4) | len(1) | payload(len)
//! End:   `VHE1` | window(2) | checksum(4)
//!
//! All integers are little-endian and pixels are non-premultiplied BGRA. The
//! encoders here are byte-for-byte identical to the OS sender so either side
//! can decode the other.

/// Start-of-frame magic, matching the OS compositor.
pub const START_MAGIC: [u8; 4] = *b"VHR1";
/// Chunk magic, matching the OS compositor.
pub const CHUNK_MAGIC: [u8; 4] = *b"VHC1";
/// End-of-frame magic, matching the OS compositor.
pub const END_MAGIC: [u8; 4] = *b"VHE1";
/// Status byte identifying a raster frame.
pub const STATUS_FRAME: u8 = 0;

/// Bytes in a start header: magic + status + width + height + len + window.
pub const START_HEADER_BYTES: usize = 19;
/// Bytes in a chunk header before the payload.
pub const CHUNK_HEADER_BYTES: usize = 9;
/// Bytes in an end header: magic + window + checksum.
pub const END_HEADER_BYTES: usize = 10;
/// Largest OS IPC message; every fragment must fit it.
pub const IPC_MESSAGE_BYTES: usize = 64;
/// Payload bytes per chunk message.
pub const CHUNK_PAYLOAD_BYTES: usize = IPC_MESSAGE_BYTES - CHUNK_HEADER_BYTES;
/// Largest accepted frame edge, matching the renderer and OS compositor.
pub const MAX_FRAME_DIMENSION: u32 = 16_384;
/// FNV-1a 32-bit offset basis.
pub const FNV_OFFSET: u32 = 0x811c_9dc5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// Dimensions are zero or exceed [`MAX_FRAME_DIMENSION`].
    BadDimensions,
    /// The byte buffer is not exactly width × height × 4.
    BadLength,
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::BadDimensions => write!(formatter, "frame dimensions are out of range"),
            FrameError::BadLength => write!(formatter, "frame length does not match dimensions"),
        }
    }
}

impl std::error::Error for FrameError {}

/// FNV-1a over `bytes`, continuing from `seed`.
pub fn fnv1a(seed: u32, bytes: &[u8]) -> u32 {
    let mut hash = seed;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// One non-premultiplied BGRA frame ready for the OS compositor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub width: u16,
    pub height: u16,
    pub bgra: Vec<u8>,
}

impl Frame {
    /// Wraps a BGRA buffer, validating dimensions and length.
    pub fn from_bgra(width: u16, height: u16, bgra: Vec<u8>) -> Result<Self, FrameError> {
        let frame = Self {
            width,
            height,
            bgra,
        };
        frame.validate()?;
        Ok(frame)
    }

    /// Converts an RGB888 canvas buffer into opaque BGRA.
    pub fn from_rgb(width: u32, height: u32, rgb: &[u8]) -> Result<Self, FrameError> {
        if width == 0 || height == 0 || width > MAX_FRAME_DIMENSION || height > MAX_FRAME_DIMENSION
        {
            return Err(FrameError::BadDimensions);
        }
        let pixels = (width as usize) * (height as usize);
        if rgb.len() != pixels * 3 {
            return Err(FrameError::BadLength);
        }
        let mut bgra = vec![0u8; pixels * 4];
        for (index, pixel) in rgb.chunks_exact(3).enumerate() {
            let base = index * 4;
            bgra[base] = pixel[2];
            bgra[base + 1] = pixel[1];
            bgra[base + 2] = pixel[0];
            bgra[base + 3] = 255;
        }
        Self::from_bgra(width as u16, height as u16, bgra)
    }

    fn validate(&self) -> Result<(), FrameError> {
        if self.width == 0
            || self.height == 0
            || u32::from(self.width) > MAX_FRAME_DIMENSION
            || u32::from(self.height) > MAX_FRAME_DIMENSION
        {
            return Err(FrameError::BadDimensions);
        }
        let expected = usize::from(self.width) * usize::from(self.height) * 4;
        if self.bgra.len() != expected {
            return Err(FrameError::BadLength);
        }
        Ok(())
    }

    /// Checksum the OS compositor records in the end fragment.
    pub fn checksum(&self) -> u32 {
        fnv1a(FNV_OFFSET, &self.bgra)
    }
}

/// A destination that consumes complete frames, such as the OS compositor.
pub trait FrameSink {
    fn present(&mut self, window: u16, frame: &Frame) -> Result<(), FrameError>;
}

/// Splits `frame` into start, chunk and end messages addressed to `window`.
pub fn encode_frame(window: u16, frame: &Frame) -> Result<Vec<Vec<u8>>, FrameError> {
    frame.validate()?;
    let mut fragments = Vec::with_capacity(frame.bgra.len() / CHUNK_PAYLOAD_BYTES + 2);

    let mut start = [0u8; START_HEADER_BYTES];
    start[..4].copy_from_slice(&START_MAGIC);
    start[4] = STATUS_FRAME;
    start[5..9].copy_from_slice(&u32::from(frame.width).to_le_bytes());
    start[9..13].copy_from_slice(&u32::from(frame.height).to_le_bytes());
    start[13..17].copy_from_slice(&(frame.bgra.len() as u32).to_le_bytes());
    start[17..19].copy_from_slice(&window.to_le_bytes());
    fragments.push(start.to_vec());

    let mut offset = 0usize;
    while offset < frame.bgra.len() {
        let len = (frame.bgra.len() - offset).min(CHUNK_PAYLOAD_BYTES);
        let mut chunk = Vec::with_capacity(CHUNK_HEADER_BYTES + len);
        chunk.extend_from_slice(&CHUNK_MAGIC);
        chunk.extend_from_slice(&(offset as u32).to_le_bytes());
        chunk.push(len as u8);
        chunk.extend_from_slice(&frame.bgra[offset..offset + len]);
        fragments.push(chunk);
        offset += len;
    }

    let mut end = [0u8; END_HEADER_BYTES];
    end[..4].copy_from_slice(&END_MAGIC);
    end[4..6].copy_from_slice(&window.to_le_bytes());
    end[6..10].copy_from_slice(&frame.checksum().to_le_bytes());
    fragments.push(end.to_vec());

    Ok(fragments)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u16, height: u16, color: [u8; 4]) -> Frame {
        let bgra = color
            .iter()
            .copied()
            .cycle()
            .take(usize::from(width) * usize::from(height) * 4)
            .collect();
        Frame::from_bgra(width, height, bgra).unwrap()
    }

    #[test]
    fn rgb_is_expanded_to_opaque_bgra() {
        let frame = Frame::from_rgb(2, 1, &[10, 20, 30, 40, 50, 60]).unwrap();
        assert_eq!(frame.width, 2);
        assert_eq!(frame.height, 1);
        assert_eq!(frame.bgra, [30, 20, 10, 255, 60, 50, 40, 255]);
    }

    #[test]
    fn mismatched_lengths_and_zero_dimensions_are_rejected() {
        assert_eq!(
            Frame::from_bgra(2, 2, vec![0; 15]).err(),
            Some(FrameError::BadLength)
        );
        assert_eq!(
            Frame::from_bgra(0, 2, Vec::new()).err(),
            Some(FrameError::BadDimensions)
        );
        assert_eq!(
            Frame::from_rgb(2, 2, &[0; 11]).err(),
            Some(FrameError::BadLength)
        );
    }

    #[test]
    fn fragments_stay_within_one_ipc_message() {
        let frame = solid(8, 8, [1, 2, 3, 255]);
        let fragments = encode_frame(9, &frame).unwrap();
        assert!(
            fragments
                .iter()
                .all(|fragment| fragment.len() <= IPC_MESSAGE_BYTES)
        );
        assert_eq!(fragments.first().unwrap()[..4], START_MAGIC);
        assert_eq!(fragments.last().unwrap()[..4], END_MAGIC);
        // 256 payload bytes / 55 per chunk -> 5 chunks, plus start and end.
        assert_eq!(fragments.len(), 7);
        assert_eq!(fragments[0][17..19], 9u16.to_le_bytes());
        assert_eq!(fragments[6][4..6], 9u16.to_le_bytes());
        assert_eq!(
            fragments[6][6..10],
            frame.checksum().to_le_bytes(),
            "end fragment must carry the frame checksum"
        );
    }

    #[test]
    fn chunk_offsets_are_contiguous() {
        let frame = solid(16, 8, [7, 8, 9, 255]);
        let fragments = encode_frame(1, &frame).unwrap();
        let mut expected = 0u32;
        for fragment in &fragments[1..fragments.len() - 1] {
            assert_eq!(fragment[..4], CHUNK_MAGIC);
            assert_eq!(fragment[4..8], expected.to_le_bytes());
            expected += u32::from(fragment[8]);
        }
        assert_eq!(expected as usize, frame.bgra.len());
    }
}
