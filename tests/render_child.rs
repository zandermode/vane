//! End-to-end checks for the sandboxed renderer process protocol.

use std::io::BufReader;
use std::process::{Command, Stdio};

use vhe_shell::render_protocol::{Frame, Request, Response, read_response, write_request};

fn spawn_child() -> std::process::Child {
    let executable = env!("CARGO_BIN_EXE_vantheor-browser");
    Command::new(executable)
        .arg("--render-child")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("render child must start")
}

#[test]
fn render_child_serves_frames_and_shuts_down() {
    let mut child = spawn_child();
    {
        let stdin = child.stdin.as_mut().expect("child stdin");
        let stdout = child.stdout.as_mut().expect("child stdout");
        let mut reader = BufReader::new(stdout);
        write_request(
            stdin,
            &Request::Render {
                width: 40,
                height: 30,
                html: "<html><body><p>hello renderer</p></body></html>".to_owned(),
                css: "p{color:#102030}".to_owned(),
            },
        )
        .expect("request is written");
        match read_response(&mut reader)
            .expect("response is read")
            .expect("renderer keeps the pipe open")
        {
            Response::Frame(frame) => {
                assert_eq!(frame.width, 40);
                // The canvas grows to fit the laid-out content.
                assert!(frame.height >= 30, "height was {}", frame.height);
                assert_eq!(
                    frame.bgra.len(),
                    frame.width as usize * frame.height as usize * 4
                );
                assert!(
                    frame.bgra.iter().any(|byte| *byte != 255),
                    "text or background must change some pixels"
                );
            }
            Response::Error(error) => panic!("renderer returned an error: {error}"),
        }
        write_request(stdin, &Request::Shutdown).expect("shutdown is written");
    }
    let status = child.wait().expect("child exits");
    assert!(status.success(), "renderer exited with {status}");
}

#[test]
fn render_child_rejects_oversized_viewports() {
    let mut child = spawn_child();
    {
        let stdin = child.stdin.as_mut().expect("child stdin");
        let stdout = child.stdout.as_mut().expect("child stdout");
        let mut reader = BufReader::new(stdout);
        write_request(
            stdin,
            &Request::Render {
                width: 100_000,
                height: 10,
                html: "<html></html>".to_owned(),
                css: String::new(),
            },
        )
        .expect("request is written");
        match read_response(&mut reader)
            .expect("response is read")
            .expect("renderer keeps the pipe open")
        {
            Response::Error(message) => assert!(message.contains("exceeds")),
            Response::Frame(Frame { .. }) => panic!("oversized viewport must be rejected"),
        }
        write_request(stdin, &Request::Shutdown).expect("shutdown is written");
    }
    assert!(child.wait().expect("child exits").success());
}
