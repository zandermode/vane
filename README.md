# Vane

[简体中文](README.zh-CN.md) · [Official website](https://vane.tianchengchuangxing.com/) · [GitHub Releases](https://github.com/2237915709ztq-cmyk/vane/releases) · [WeChat community](#join-the-community)

Vane, developed as Vantheor Browser, is an experimental Rust browser and rendering engine for the Vantheor OS project. The Windows preview opens local HTML or a plain HTTP page, displays it in a Win32 window, and can export the software-rendered result as a PPM image.

## Download and run

1. Download [Vane 0.1.0 for Windows x86-64](https://github.com/2237915709ztq-cmyk/vane/releases/download/v0.1.0/vane-windows-x86_64.zip) and extract the archive.
2. Open PowerShell in the extracted directory and run the bundled example.

```
.\vantheor-browser.exe --page fixtures/minimal.html --window
```

Press F5 to render again. Press Esc to close the window. Add `--gpu` to request Direct3D 11 presentation.

To export the example as a PPM image, run:

```
.\vantheor-browser.exe --page fixtures/minimal.html --out render.ppm --viewport 800x600
```

## Current capabilities

- Vane implements subsets of HTML, CSS, JavaScript, DOM events, and Manifest V3 extensions.
- The engine includes retained rendering, incremental layout and painting, a software rasterizer, and optional Direct3D 11 presentation on Windows.
- The HTTP/1.1 client supports basic browsing experiments. HTTPS and HTTP/2 are currently unsupported.
- The Vane frame protocol has integration tests against the Vantheor OS compositor. The full browser engine currently runs on the host and has yet to run as a Vantheor OS userspace process.

See the [compatibility matrix](COMPATIBILITY.md) for individual API and rendering limitations.

## Build from source

Install Rust with rustup. For Windows, the verified build uses the x86-64 GNU toolchain:

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
cargo +stable-x86_64-pc-windows-gnu build --release --locked
cargo +stable-x86_64-pc-windows-gnu test --workspace --locked
```

If MinGW cannot link files under a path containing non-ASCII characters, use an ASCII-only checkout or set `CARGO_TARGET_DIR` to an ASCII-only path. Shared Vantheor OS components used by Vane are included in [shared/](shared/), so a standalone checkout is sufficient.

- [Architecture](ARCHITECTURE.md)
- [Dependencies](DEPENDENCIES.md)

## Feedback and contributions

Open a [GitHub issue](https://github.com/2237915709ztq-cmyk/vane/issues/new/choose) to report a bug or suggest a feature. For changes to the code or documentation, see the [contributing guide](CONTRIBUTING.md). Planned work is listed in the [roadmap](ROADMAP.md).

## Join the community

Scan the QR code in WeChat to join the Vantheor OS group for discussions about Vantheor OS, Vane, and Yaoyan.

![WeChat QR code for the Vantheor OS group](docs/community-wechat.png)

This invitation code is valid before December 18, 2026.

## License

[Apache License 2.0](LICENSE).
