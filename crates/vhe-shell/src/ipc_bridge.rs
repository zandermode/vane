//! Framing layer over Vantheor OS's fixed-size IPC queues.
//!
//! The kernel [`vantheor_ipc`] transport carries at most 64 bytes per message.
//! Browser traffic (navigation, DOM and script messages) can be larger, so this
//! module splits payloads into numbered fragments and reassembles them on the
//! receiving side. It uses the real OS queue type rather than a local stand-in.

use vantheor_ipc::{Error as IpcError, Ipc, MAX_MESSAGE_BYTES};

/// `kind` (1) + `index` (1) + `count` (1) + payload length (2).
const HEADER_BYTES: usize = 5;

/// Largest payload a single fragment can carry.
pub const MAX_FRAME_PAYLOAD: usize = MAX_MESSAGE_BYTES - HEADER_BYTES;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeError {
    Ipc(IpcError),
    TooLarge(usize),
    Malformed(&'static str),
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BridgeError::Ipc(error) => write!(formatter, "ipc error: {error:?}"),
            BridgeError::TooLarge(bytes) => {
                write!(
                    formatter,
                    "payload of {bytes} bytes needs too many fragments"
                )
            }
            BridgeError::Malformed(reason) => write!(formatter, "malformed frame: {reason}"),
        }
    }
}

impl std::error::Error for BridgeError {}

/// Splits `payload` into fragments and sends them over `channel`.
pub fn send_message(
    ipc: &mut Ipc,
    channel: usize,
    kind: u8,
    payload: &[u8],
) -> Result<(), BridgeError> {
    let count = if payload.is_empty() {
        1
    } else {
        payload.len().div_ceil(MAX_FRAME_PAYLOAD)
    };
    if count > usize::from(u8::MAX) {
        return Err(BridgeError::TooLarge(payload.len()));
    }
    for index in 0..count {
        let start = index * MAX_FRAME_PAYLOAD;
        let end = (start + MAX_FRAME_PAYLOAD).min(payload.len());
        let chunk = &payload[start..end];
        let mut frame = [0u8; MAX_MESSAGE_BYTES];
        frame[0] = kind;
        frame[1] = index as u8;
        frame[2] = count as u8;
        frame[3] = chunk.len() as u8;
        frame[4] = (chunk.len() >> 8) as u8;
        frame[HEADER_BYTES..HEADER_BYTES + chunk.len()].copy_from_slice(chunk);
        ipc.send(channel, &frame[..HEADER_BYTES + chunk.len()])
            .map_err(BridgeError::Ipc)?;
    }
    Ok(())
}

/// Reassembles fragmented messages from one channel.
///
/// One message may be in flight at a time; fragments must arrive in order,
/// which the OS queue's FIFO behaviour guarantees.
#[derive(Default)]
pub struct Assembler {
    kind: u8,
    count: u8,
    next: u8,
    data: Vec<u8>,
}

impl Assembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Pops one fragment and returns the completed message when the last
    /// fragment arrives. Returns `Ok(None)` when the queue is empty or the
    /// message is still incomplete.
    pub fn receive(
        &mut self,
        ipc: &mut Ipc,
        channel: usize,
    ) -> Result<Option<(u8, Vec<u8>)>, BridgeError> {
        let mut frame = [0u8; MAX_MESSAGE_BYTES];
        let len = match ipc.try_receive(channel, &mut frame) {
            Ok(len) => len,
            Err(IpcError::QueueEmpty) => return Ok(None),
            Err(error) => return Err(BridgeError::Ipc(error)),
        };
        if len < HEADER_BYTES {
            return Err(BridgeError::Malformed("frame shorter than header"));
        }
        let kind = frame[0];
        let index = frame[1];
        let count = frame[2];
        let payload_len = u16::from_le_bytes([frame[3], frame[4]]) as usize;
        if count == 0 || index >= count {
            return Err(BridgeError::Malformed("invalid fragment index"));
        }
        if payload_len > MAX_FRAME_PAYLOAD || HEADER_BYTES + payload_len > len {
            return Err(BridgeError::Malformed("payload length out of range"));
        }
        if index == 0 {
            self.kind = kind;
            self.count = count;
            self.next = 0;
            self.data.clear();
        } else if self.count != count || self.next != index || self.kind != kind {
            return Err(BridgeError::Malformed("fragments out of order"));
        }
        self.data
            .extend_from_slice(&frame[HEADER_BYTES..HEADER_BYTES + payload_len]);
        self.next += 1;
        if self.next == self.count {
            self.count = 0;
            self.next = 0;
            return Ok(Some((self.kind, std::mem::take(&mut self.data))));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_a_multi_fragment_payload() {
        let mut ipc = Ipc::new();
        let channel = ipc.create().expect("channel");
        let payload: Vec<u8> = (0..300u32).map(|value| value as u8).collect();
        send_message(&mut ipc, channel, 7, &payload).expect("send");
        let mut assembler = Assembler::new();
        let mut completed = None;
        for _ in 0..16 {
            if let Some(message) = assembler.receive(&mut ipc, channel).expect("receive") {
                completed = Some(message);
                break;
            }
        }
        let (kind, received) = completed.expect("complete");
        assert_eq!(kind, 7);
        assert_eq!(received, payload);
        assert_eq!(assembler.receive(&mut ipc, channel), Ok(None));
    }

    #[test]
    fn round_trips_an_empty_payload() {
        let mut ipc = Ipc::new();
        let channel = ipc.create().expect("channel");
        send_message(&mut ipc, channel, 1, &[]).expect("send");
        let mut assembler = Assembler::new();
        let (kind, received) = assembler
            .receive(&mut ipc, channel)
            .expect("receive")
            .expect("complete");
        assert_eq!(kind, 1);
        assert!(received.is_empty());
    }

    #[test]
    fn preserves_fifo_order_between_messages() {
        let mut ipc = Ipc::new();
        let channel = ipc.create().expect("channel");
        send_message(&mut ipc, channel, 1, b"first").expect("send first");
        send_message(&mut ipc, channel, 2, b"second").expect("send second");
        let mut assembler = Assembler::new();
        assert_eq!(
            assembler.receive(&mut ipc, channel),
            Ok(Some((1, b"first".to_vec())))
        );
        assert_eq!(
            assembler.receive(&mut ipc, channel),
            Ok(Some((2, b"second".to_vec())))
        );
    }

    #[test]
    fn rejects_payloads_that_need_more_than_255_fragments() {
        let mut ipc = Ipc::new();
        let channel = ipc.create().expect("channel");
        let oversized = vec![0u8; 255 * MAX_FRAME_PAYLOAD + 1];
        assert_eq!(
            send_message(&mut ipc, channel, 1, &oversized),
            Err(BridgeError::TooLarge(oversized.len()))
        );
    }
}
