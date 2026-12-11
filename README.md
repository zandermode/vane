# Vane

[简体中文](README.zh-CN.md) · [Official website](https://vane.tianchengchuangxing.com/) · [GitHub Releases](https://github.com/2237915709ztq-cmyk/vane/releases) · [WeChat community](#join-the-community)

Vane is an experimental browser and web engine written in Rust for the Vantheor OS project. It makes the steps involved in rendering a page easy to inspect. Run the same local HTML through a native Windows window and a command-line renderer, then examine the document tree, drawing operations, or final pixels.

Try changing the highlight color in the bundled example and render it again. The terminal shows the number of elements, CSS rules, line boxes, and paint commands alongside a checksum of the resulting frame.

![Vane rendering the bundled local HTML example](docs/rendering-preview.png)

## Try it on Windows

1. Download and extract [Vane 0.1.0 for Windows x86-64](https://github.com/2237915709ztq-cmyk/vane/releases/download/v0.1.0/vane-windows-x86_64.zip).
2. Open PowerShell in the folder containing `vantheor-browser.exe` and run the bundled HTML example.

```powershell
.\vantheor-browser.exe --page fixtures/minimal.html --out vane-preview.ppm --viewport 800x600 --dump-dom --dump-commands
```

Vane writes `vane-preview.ppm` in the extracted folder and prints the DOM and paint commands. The following command opens the page in a Win32 window.

```powershell
.\vantheor-browser.exe --page fixtures/minimal.html --window
```

Press F5 to render again or Esc to close the window. Add `--gpu` to request Direct3D 11 presentation.

## How the engine works

1. **Parse the page.** `vhe-html` turns the source into a DOM tree. The tree-walk interpreter in `vhe-js` can run supported inline JavaScript against that tree before styling.
2. **Resolve styles and layout.** `vhe-css` parses rules, `vhe-style` applies the CSS cascade, and `vhe-layout` computes block geometry and wraps inline content into lines.
3. **Draw the frame.** `vhe-paint` creates an ordered list of operations such as filling a rectangle or drawing text. It rasterizes the list on the CPU. The CLI can save the resulting pixels as a PPM image, and `vhe-shell` can present them in a Win32 window.
4. **Run supported extensions.** `vhe-ext` reads Manifest V3 manifests, checks permissions, and runs supported content scripts in separate interpreter contexts. Its implemented APIs include local extension storage and runtime messaging.

See the [architecture guide](ARCHITECTURE.md) for data flow and the [compatibility matrix](COMPATIBILITY.md) for supported syntax and APIs.

## Preview status

| Area | What to expect |
| --- | --- |
| Web pages | Local HTML and plain HTTP/1.1 pages are available. HTTPS and HTTP/2 are currently unsupported. |
| Standards coverage | HTML, CSS, JavaScript, DOM events, and Manifest V3 support cover subsets of their respective specifications. |
| Windows shell | A Win32 window presents the page. Clickable tabs and address-bar controls are still pending. |
| Vantheor OS | Integration tests check the frame format against the OS compositor. Running the browser as a Vantheor OS userspace process remains planned. |

## Build from source

Install Rust with rustup. For Windows, the verified build uses the x86-64 GNU toolchain:

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
cargo +stable-x86_64-pc-windows-gnu build --release --locked
cargo +stable-x86_64-pc-windows-gnu test --workspace --locked
```

If MinGW cannot link files under a path containing non-ASCII characters, use an ASCII-only checkout or set `CARGO_TARGET_DIR` to an ASCII-only path. Shared Vantheor OS components used by Vane are included in [shared/](shared/), so a standalone checkout is sufficient.

- [Dependencies](DEPENDENCIES.md)

## Feedback and contributions

Open a [GitHub issue](https://github.com/2237915709ztq-cmyk/vane/issues/new/choose) to report a bug or suggest a feature. For changes to the code or documentation, see the [contributing guide](CONTRIBUTING.md). Planned work is listed in the [roadmap](ROADMAP.md).

## Join the community

Scan the QR code in WeChat to join the Vantheor OS group for discussions about Vantheor OS, Vane, and Yaoyan.

![WeChat QR code for the Vantheor OS group](docs/community-wechat.png)

This invitation code is valid before December 18, 2026.

## License

[Apache License 2.0](LICENSE).
