//! Cross-repository protocol proof.
//!
//! These tests build frames with the browser kernel's encoder and decode them
//! with the real OS compositor crate, and verify the OS sender produces the
//! same bytes. They are the executable contract between the two repositories:
//! if either side changes the `VHR1`/`VHC1`/`VHE1` framing, this fails.

use vantheor_compositor::{Compositor, FrameReceiver, send_frame};
use vantheor_ipc::{Ipc, MAX_MESSAGE_BYTES};
use vhe_kernel::{BrowserKernel, Frame, encode_frame};

fn gradient_rgb(width: u32, height: u32) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((width * height * 3) as usize);
    for index in 0..width * height {
        rgb.push((index % 251) as u8);
        rgb.push((index % 239) as u8);
        rgb.push((index % 223) as u8);
    }
    rgb
}

#[test]
fn kernel_fragments_decode_with_the_os_receiver() {
    let mut kernel = BrowserKernel::new(3, 16, 12);
    kernel.open_tab(
        "https://example.test/",
        "Example",
        "<body><p>kernel frame</p></body>",
    );
    let frame = kernel.render_active().unwrap().unwrap();
    let fragments = encode_frame(3, &frame).unwrap();

    let mut storage = vec![0u8; frame.bgra.len()];
    let mut receiver = FrameReceiver::new(&mut storage);
    for fragment in &fragments {
        assert!(
            fragment.len() <= MAX_MESSAGE_BYTES,
            "fragment {} exceeds one IPC message",
            fragment.len()
        );
        receiver.push(fragment).unwrap();
    }
    assert_eq!(receiver.payload(), &frame.bgra);
}

#[test]
fn our_encoder_matches_the_os_sender_byte_for_byte() {
    let frame = Frame::from_rgb(4, 4, &gradient_rgb(4, 4)).unwrap();
    let ours = encode_frame(5, &frame).unwrap();

    let mut ipc = Ipc::new();
    let channel = ipc.create().unwrap();
    send_frame(&mut ipc, channel, 5, 4, 4, &frame.bgra).unwrap();

    let mut theirs = Vec::new();
    let mut scratch = [0u8; MAX_MESSAGE_BYTES];
    while ipc.pending(channel).unwrap() > 0 {
        let len = ipc.try_receive(channel, &mut scratch).unwrap();
        theirs.push(scratch[..len].to_vec());
    }
    assert_eq!(ours, theirs);
}

#[test]
fn os_compositor_presents_a_kernel_frame() {
    // 4 × 4 is 64 bytes: start + one chunk + end, well inside the 8-message
    // channel queue, so the real OS sender can carry it.
    let frame = Frame::from_rgb(4, 4, &gradient_rgb(4, 4)).unwrap();
    let fragments = encode_frame(9, &frame).unwrap();

    let mut ipc = Ipc::new();
    let channel = ipc.create().unwrap();
    let mut storage = vec![0u8; frame.bgra.len()];
    let mut receiver = FrameReceiver::new(&mut storage);
    for fragment in &fragments {
        receiver.push(fragment).unwrap();
    }
    let meta = receiver.poll(&mut ipc, channel).unwrap().unwrap();
    assert_eq!(meta.window, 9);
    assert_eq!((meta.width, meta.height), (4, 4));
    assert_eq!(receiver.payload(), &frame.bgra);

    let mut surface = vec![0u8; 6 * 6 * 4];
    let mut compositor = Compositor::new(&mut surface, 6, 6).unwrap();
    compositor.clear([0, 0, 0, 255]);
    compositor.place(meta.window, 1, 1).unwrap();
    compositor
        .present(meta.window, meta.width, meta.height, receiver.payload())
        .unwrap();

    for y in 0..4u16 {
        for x in 0..4u16 {
            let offset = (usize::from(y) * 4 + usize::from(x)) * 4;
            let expected = [
                frame.bgra[offset],
                frame.bgra[offset + 1],
                frame.bgra[offset + 2],
                frame.bgra[offset + 3],
            ];
            assert_eq!(compositor.pixel(x + 1, y + 1), Some(expected));
        }
    }
    assert_eq!(compositor.pixel(0, 0), Some([0, 0, 0, 255]));
    assert_eq!(compositor.window_count(), 1);
}

#[test]
fn corrupt_fragments_from_any_source_are_rejected() {
    let frame = Frame::from_rgb(4, 4, &gradient_rgb(4, 4)).unwrap();
    let mut fragments = encode_frame(1, &frame).unwrap();
    // Flip a payload byte in the single chunk; the checksum must catch it.
    let chunk = &mut fragments[1];
    let last = chunk.len() - 1;
    chunk[last] ^= 0xff;

    let mut storage = vec![0u8; frame.bgra.len()];
    let mut receiver = FrameReceiver::new(&mut storage);
    let mut error = None;
    for fragment in &fragments {
        if let Err(failure) = receiver.push(fragment) {
            error = Some(failure);
            break;
        }
    }
    assert!(error.is_some(), "a corrupted frame must not assemble");
    assert!(receiver.payload().is_empty());
}
