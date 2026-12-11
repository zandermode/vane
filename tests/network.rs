//! End-to-end check: fetch a page over a real TCP socket, then render it with
//! its inline script applied.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use vantheor_browser::render_source_with_scripts;
use vhe_net::Client;

#[test]
fn fetches_remote_page_and_renders_inline_script() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let html = "<!doctype html><html><body><div id='app'></div>\
                <script>document.getElementById('app').textContent = 'network';</script>\
                </body></html>";
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{}",
        html.len(),
        html
    );
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0u8; 1024];
        let read = stream.read(&mut request).unwrap();
        assert!(String::from_utf8_lossy(&request[..read]).starts_with("GET / HTTP/1.1\r\n"));
        stream.write_all(response.as_bytes()).unwrap();
        stream.flush().unwrap();
    });

    let page = Client::with_defaults()
        .get(&format!("http://{address}/"))
        .expect("fetch page");
    assert_eq!(page.status, 200);
    assert!(page.text().contains("id='app'"));

    let result = render_source_with_scripts(&page.text(), "", 320, 200);
    assert!(result.js_error.is_none(), "{:?}", result.js_error);
    let app = result.document.get_element_by_id("app").expect("#app");
    assert_eq!(result.document.text_content(app), "network");
    assert!(result.element_count() >= 3);

    server.join().unwrap();
}
