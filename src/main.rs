//! Command line entry point for the Phase 1 host test harness.
//!
//! Usage:
//!   vantheor-browser [--page <file|http://url>] [--css <file>] [--out <file.ppm>]
//!                    [--profile <dir>] [--viewport WxH] [--dump-dom] [--dump-commands]
//!                    [--dump-ui] [--window] [--multi-process] [--gpu] [--probe-gpu]
//!
//! `--render-child` turns the binary into a sandboxed renderer that speaks the
//! binary protocol in [`vhe_shell::render_protocol`] over stdin/stdout. It is
//! only meant to be spawned by [`vhe_shell::process::RendererPool`].

use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use vantheor_browser::{MAX_VIEWPORT_DIMENSION, render_source_with_scripts};
use vhe_html::{Document, NodeData, NodeId};
use vhe_layout::{Flow, Layout, LayoutBox};
use vhe_paint::PaintCommand;
use vhe_store::{CookieJar, HttpCache, Session};
use vhe_ui::Browser;

/// Maximum page or stylesheet bytes accepted from disk or network.
const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;

fn main() -> ExitCode {
    let options = match Options::parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("error: {message}");
            eprintln!("{}", Options::USAGE);
            return ExitCode::from(2);
        }
    };

    if options.render_child {
        return render_child();
    }

    if options.install_extension.is_some()
        || options.uninstall_extension.is_some()
        || options.list_extensions
    {
        return match extension_command(&options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::from(1)
            }
        };
    }

    if options.probe_gpu {
        return match probe_gpu() {
            Ok(message) => {
                println!("{message}");
                ExitCode::SUCCESS
            }
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::from(1)
            }
        };
    }

    let (source, page_label) = match load_page(
        &options.page,
        options.profile.as_deref(),
        options.vfs.as_deref(),
    ) {
        Ok(page) => page,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(1);
        }
    };

    let extra_css = match &options.css {
        Some(path) => match read_source(path) {
            Ok(css) => css,
            Err(message) => {
                eprintln!("error: {message}");
                return ExitCode::from(1);
            }
        },
        None => String::new(),
    };

    if options.window {
        let origin = page_origin(&page_label);
        return match open_window(
            &source,
            &extra_css,
            options.width,
            options.height,
            &origin,
            options.multi_process,
            options.gpu,
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::from(1)
            }
        };
    }

    let result = render_source_with_scripts(&source, &extra_css, options.width, options.height);

    println!("Vantheor Browser - Phase 1 render");
    println!("  page            : {page_label}");
    println!(
        "  viewport        : {}x{}",
        result.canvas.width(),
        result.canvas.height()
    );
    println!("  elements        : {}", result.element_count());
    println!("  author rules    : {}", result.rule_count);
    println!("  skipped at-rules: {}", result.skipped_at_rules);
    let (lines, fragments) = layout_stats(&result.layout);
    println!("  line boxes      : {lines}");
    println!("  inline fragments: {fragments}");
    println!("  paint commands  : {}", result.commands.len());
    println!("  checksum (FNV-1a): {:08x}", result.canvas.checksum());

    if !result.js_output.is_empty() {
        println!("\nscript console:");
        for line in result.js_output.lines() {
            println!("  {line}");
        }
    }
    if let Some(error) = &result.js_error {
        println!("\nscript error: {error}");
    }

    if options.dump_dom {
        println!("\nDOM:");
        dump_node(&result.document, result.document.root(), 0);
    }

    if options.dump_commands {
        println!("\nPaint commands:");
        for (index, command) in result.commands.iter().enumerate() {
            println!("  [{index}] {}", describe_command(command));
        }
    }

    if options.dump_ui {
        let mut browser = Browser::new();
        browser.navigate_to(page_label.clone(), 0);
        browser.finish_load(page_label.clone());
        println!("\nBrowser shell HTML:\n{}", vhe_ui::shell::render(&browser));
    }

    let ppm = result.canvas.to_ppm();
    match std::fs::write(&options.out, &ppm) {
        Ok(()) => println!("\nwrote {} ({} bytes)", options.out, ppm.len()),
        Err(error) => {
            eprintln!("error: cannot write {}: {error}", options.out);
            return ExitCode::from(1);
        }
    }

    ExitCode::SUCCESS
}

/// Serves render requests from the parent browser until it asks for shutdown.
///
/// This is the child half of [`vhe_shell::render_protocol`]; stdout carries only
/// protocol frames so the parent can parse them.
fn render_child() -> ExitCode {
    use vhe_shell::render_protocol::{Request, read_request, write_response};

    let stdin = std::io::stdin();
    let mut input = std::io::BufReader::new(stdin.lock());
    let stdout = std::io::stdout();
    let mut output = std::io::BufWriter::new(stdout.lock());
    loop {
        let request = match read_request(&mut input) {
            Ok(Some(request)) => request,
            Ok(None) => break,
            Err(error) => {
                eprintln!("error: {error}");
                return ExitCode::from(1);
            }
        };
        let response = match request {
            Request::Shutdown => break,
            Request::Render {
                width,
                height,
                html,
                css,
            } => render_frame(&html, &css, width, height),
        };
        if let Err(error) = write_response(&mut output, &response) {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}

fn render_frame(
    html: &str,
    css: &str,
    width: u32,
    height: u32,
) -> vhe_shell::render_protocol::Response {
    use vhe_shell::render_protocol::{Frame, Response};

    if width == 0 || height == 0 {
        return Response::Error("viewport dimensions must be greater than zero".to_owned());
    }
    if width > MAX_VIEWPORT_DIMENSION || height > MAX_VIEWPORT_DIMENSION {
        return Response::Error(format!(
            "viewport {width}x{height} exceeds the {MAX_VIEWPORT_DIMENSION}-pixel limit"
        ));
    }
    let result = render_source_with_scripts(html, css, width, height);
    let mut surface = vhe_shell::Surface::new(result.canvas.width(), result.canvas.height());
    surface.present(&result.canvas);
    Response::Frame(Frame {
        width: surface.width(),
        height: surface.height(),
        bgra: surface.to_bgra(),
    })
}

/// Installs, removes or lists extensions in the managed extensions directory.
fn extension_command(options: &Options) -> Result<(), String> {
    let root = &options.extensions_dir;
    if let Some(path) = &options.install_extension {
        let package = vhe_ext::read_package(path).map_err(|error| error.to_string())?;
        let installed = vhe_ext::install(
            &package,
            root,
            &options.trusted_keys,
            vhe_ext::InstallOptions {
                allow_unpacked: options.allow_unpacked,
            },
        )
        .map_err(|error| error.to_string())?;
        println!(
            "installed {} {} ({}) at {}",
            installed.id,
            installed.version,
            if installed.signed {
                "signed"
            } else {
                "unpacked"
            },
            installed.path.display()
        );
    }
    if let Some(id) = &options.uninstall_extension {
        let removed = vhe_ext::uninstall(root, id).map_err(|error| error.to_string())?;
        println!("{} {id}", if removed { "removed" } else { "not installed" });
    }
    if options.list_extensions {
        let entries = vhe_ext::list_installed(root).map_err(|error| error.to_string())?;
        for entry in entries {
            println!(
                "{} {} {} {}",
                entry.id,
                entry.version,
                if entry.signed { "signed" } else { "unpacked" },
                entry.digest
            );
        }
    }
    Ok(())
}

fn parse_hex_key(value: &str) -> Result<[u8; 32], String> {
    let text = value.trim();
    if text.len() != 64 {
        return Err(format!(
            "trusted key must be 64 hex characters, got {}",
            text.len()
        ));
    }
    let mut key = [0u8; 32];
    for (index, chunk) in text.as_bytes().chunks(2).enumerate() {
        let pair = std::str::from_utf8(chunk)
            .map_err(|_| "trusted key contains non-ASCII characters".to_owned())?;
        key[index] = u8::from_str_radix(pair, 16)
            .map_err(|_| format!("trusted key contains a non-hex pair '{pair}'"))?;
    }
    Ok(key)
}

/// Site key used to pick (and isolate) a renderer process per origin.
fn page_origin(page_label: &str) -> String {
    for scheme in ["http://", "https://"] {
        if let Some(rest) = page_label.strip_prefix(scheme) {
            let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
            return format!("{scheme}{host}");
        }
    }
    "local".to_owned()
}

#[cfg(windows)]
fn open_window(
    source: &str,
    extra_css: &str,
    width: u32,
    height: u32,
    origin: &str,
    multi_process: bool,
    gpu: bool,
) -> Result<(), String> {
    use vhe_shell::{InputEvent, Key};

    let mut window = vhe_shell::window::Window::open("Vantheor Browser", width, height)?;
    if gpu {
        match window.enable_gpu() {
            Ok(backend) => println!("presentation backend: {backend}"),
            Err(error) => {
                eprintln!("warning: {error}; falling back to software presentation");
                println!("presentation backend: software");
            }
        }
    } else {
        println!("presentation backend: software");
    }

    let mut pool = if multi_process {
        let executable = std::env::current_exe()
            .map_err(|error| format!("cannot locate the browser executable: {error}"))?;
        Some(vhe_shell::process::RendererPool::new(
            vhe_shell::process::RendererConfig::new(executable),
        ))
    } else {
        None
    };

    let mut surface = vhe_shell::Surface::new(width, height);
    if let Some(pool) = pool.as_mut() {
        paint_multiprocess(&window, pool, origin, source, extra_css, width, height)?;
    } else {
        paint_window(&window, &mut surface, source, extra_css, width, height)?;
    }

    loop {
        std::thread::sleep(std::time::Duration::from_millis(4));
        let mut exit = false;
        let mut redraw = false;
        for event in window.poll_events() {
            match event {
                InputEvent::Close => exit = true,
                InputEvent::KeyDown {
                    key: Key::Escape, ..
                } => exit = true,
                InputEvent::KeyDown { key: Key::F(5), .. } => redraw = true,
                InputEvent::Resize { .. } => redraw = true,
                _ => {}
            }
        }
        if exit {
            break;
        }
        if redraw {
            let (width, height) = window.client_size();
            if width == 0 || height == 0 {
                continue;
            }
            if let Some(pool) = pool.as_mut() {
                paint_multiprocess(&window, pool, origin, source, extra_css, width, height)?;
            } else {
                surface.resize(width, height);
                paint_window(&window, &mut surface, source, extra_css, width, height)?;
            }
        }
    }
    if let Some(mut pool) = pool {
        pool.shutdown();
    }
    Ok(())
}

#[cfg(windows)]
fn paint_window(
    window: &vhe_shell::window::Window,
    surface: &mut vhe_shell::Surface,
    source: &str,
    extra_css: &str,
    width: u32,
    height: u32,
) -> Result<(), String> {
    let result = render_source_with_scripts(source, extra_css, width, height);
    present_surface(window, surface, &result.canvas)
}

/// Presents only the damaged region; an unchanged frame skips presentation.
#[cfg(windows)]
fn present_surface(
    window: &vhe_shell::window::Window,
    surface: &mut vhe_shell::Surface,
    canvas: &vhe_paint::Canvas,
) -> Result<(), String> {
    let Some(damage) = surface.present(canvas) else {
        return Ok(());
    };
    let whole_surface = damage.x == 0
        && damage.y == 0
        && damage.width == surface.width()
        && damage.height == surface.height();
    if whole_surface {
        window.present(surface)
    } else {
        window.present_damage(surface, damage)
    }
}

#[cfg(windows)]
fn paint_multiprocess(
    window: &vhe_shell::window::Window,
    pool: &mut vhe_shell::process::RendererPool,
    origin: &str,
    source: &str,
    extra_css: &str,
    width: u32,
    height: u32,
) -> Result<(), String> {
    use vhe_shell::process::ProcessError;

    match pool.render(origin, source, extra_css, width, height) {
        Ok(frame) => window.present_bgra(&frame.bgra, frame.width, frame.height),
        Err(
            error @ (ProcessError::Crashed(_)
            | ProcessError::Timeout
            | ProcessError::Renderer(_)
            | ProcessError::RestartLimit { .. }),
        ) => {
            eprintln!("renderer error: {error}");
            let html = error_page(&format!("Renderer failure.\n\n{error}"));
            let result = render_source_with_scripts(&html, "", width, height);
            let mut crash_surface =
                vhe_shell::Surface::new(result.canvas.width(), result.canvas.height());
            crash_surface.present(&result.canvas);
            window.present(&crash_surface)
        }
        Err(error) => Err(error.to_string()),
    }
}

/// Minimal crash page shown when a renderer keeps failing.
#[cfg(windows)]
fn error_page(message: &str) -> String {
    let escaped = message
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\n', "<br>");
    format!(
        "<!doctype html><html><head><style>\
body{{font-family:sans-serif;background:#202124;color:#e8eaed;padding:32px;line-height:1.5}}\
h1{{font-size:22px}}pre{{white-space:pre-wrap;color:#f28b82}}</style></head><body>\
<h1>Renderer crashed</h1>\
<p>This page could not be rendered in its sandbox. Press F5 to reload.</p>\
<pre>{escaped}</pre></body></html>"
    )
}

#[cfg(windows)]
fn probe_gpu() -> Result<String, String> {
    vhe_shell::gpu::GpuPresenter::probe()
}

#[cfg(not(windows))]
fn probe_gpu() -> Result<String, String> {
    Err("the GPU backend is only available on Windows".to_owned())
}

#[cfg(not(windows))]
fn open_window(
    _source: &str,
    _extra_css: &str,
    _width: u32,
    _height: u32,
    _origin: &str,
    _multi_process: bool,
    _gpu: bool,
) -> Result<(), String> {
    Err("the native window backend is only available on Windows".to_owned())
}

fn load_page(
    page: &str,
    profile: Option<&Path>,
    vfs: Option<&Path>,
) -> Result<(String, String), String> {
    if page.starts_with("http://") || page.starts_with("https://") {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or(0);
        let mut session = Session::with_defaults();
        // The VANTHEOR FS volume is an alternative profile store for cookies;
        // it uses the same on-disk format as the Vantheor OS kernel.
        let mut volume =
            match vfs {
                Some(path) => Some(vhe_store::VfsVolume::open(path).map_err(|error| {
                    format!("cannot mount vfs volume {}: {error}", path.display())
                })?),
                None => None,
            };
        if let Some(directory) = profile {
            std::fs::create_dir_all(directory).map_err(|error| {
                format!("cannot create profile {}: {error}", directory.display())
            })?;
            let cookies = directory.join("cookies.tsv");
            if cookies.exists() {
                *session.cookies_mut() = CookieJar::load(&cookies)
                    .map_err(|error| format!("cannot load cookies: {error}"))?;
            }
            *session.cache_mut() = HttpCache::load(&directory.join("cache"))
                .map_err(|error| format!("cannot load cache: {error}"))?;
        }
        if let Some(volume) = volume.as_mut() {
            if volume.contains("cookies.tsv") {
                let bytes = volume
                    .get("cookies.tsv")
                    .map_err(|error| format!("cannot read vfs cookies: {error}"))?;
                let text = String::from_utf8(bytes)
                    .map_err(|_| "vfs cookies are not valid UTF-8".to_owned())?;
                *session.cookies_mut() = CookieJar::from_tsv(&text);
            }
        }
        let response = session
            .fetch(page, now)
            .map_err(|error| format!("cannot fetch {page}: {error}"))?;
        if let Some(directory) = profile {
            session
                .cookies()
                .save(&directory.join("cookies.tsv"))
                .map_err(|error| format!("cannot save cookies: {error}"))?;
            session
                .cache()
                .save(&directory.join("cache"))
                .map_err(|error| format!("cannot save cache: {error}"))?;
        }
        if let Some(volume) = volume.as_mut() {
            volume
                .put("cookies.tsv", session.cookies().to_tsv().as_bytes())
                .map_err(|error| format!("cannot write vfs cookies: {error}"))?;
        }
        if response.body.len() > MAX_SOURCE_BYTES {
            return Err(format!(
                "page {} exceeds the {MAX_SOURCE_BYTES}-byte source budget",
                response.url
            ));
        }
        let text = String::from_utf8(response.body)
            .map_err(|_| format!("page {} is not valid UTF-8", response.url))?;
        return Ok((text, response.url));
    }
    Ok((read_source(page)?, page.to_owned()))
}

fn read_source(path: &str) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("cannot read {path}: {error}"))?;
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(format!(
            "{path} exceeds the {MAX_SOURCE_BYTES}-byte source budget"
        ));
    }
    String::from_utf8(bytes).map_err(|_| format!("{path} is not valid UTF-8"))
}

struct Options {
    page: String,
    css: Option<String>,
    out: String,
    profile: Option<std::path::PathBuf>,
    vfs: Option<std::path::PathBuf>,
    width: u32,
    height: u32,
    dump_dom: bool,
    dump_commands: bool,
    dump_ui: bool,
    window: bool,
    multi_process: bool,
    gpu: bool,
    probe_gpu: bool,
    render_child: bool,
    extensions_dir: std::path::PathBuf,
    install_extension: Option<std::path::PathBuf>,
    uninstall_extension: Option<String>,
    list_extensions: bool,
    trusted_keys: Vec<[u8; 32]>,
    allow_unpacked: bool,
}

impl Options {
    const USAGE: &'static str = "usage: vantheor-browser [--page <file|http://url>] [--css <file>] \
[--out <file.ppm>] [--profile <dir>] [--vfs <image>] [--viewport WxH] [--dump-dom] \
[--dump-commands] [--dump-ui] [--window] [--multi-process] [--gpu] [--probe-gpu] \
[--render-child] [--extensions-dir <dir>] [--install-extension <dir>] \
[--uninstall-extension <id>] [--list-extensions] [--trusted-key <hex>] [--allow-unpacked]";

    fn parse(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Options {
            page: "fixtures/minimal.html".to_owned(),
            css: None,
            out: "render.ppm".to_owned(),
            profile: None,
            vfs: None,
            width: 800,
            height: 600,
            dump_dom: false,
            dump_commands: false,
            dump_ui: false,
            window: false,
            multi_process: false,
            gpu: false,
            probe_gpu: false,
            render_child: false,
            extensions_dir: std::path::PathBuf::from("extensions"),
            install_extension: None,
            uninstall_extension: None,
            list_extensions: false,
            trusted_keys: Vec::new(),
            allow_unpacked: false,
        };
        let mut args = args.peekable();
        while let Some(argument) = args.next() {
            match argument.as_str() {
                "--page" => options.page = next_value(&mut args, "--page")?,
                "--css" => options.css = Some(next_value(&mut args, "--css")?),
                "--out" => options.out = next_value(&mut args, "--out")?,
                "--profile" => {
                    options.profile = Some(next_value(&mut args, "--profile")?.into());
                }
                "--vfs" => {
                    options.vfs = Some(next_value(&mut args, "--vfs")?.into());
                }
                "--viewport" => {
                    let value = next_value(&mut args, "--viewport")?;
                    let (width, height) = parse_viewport(&value)?;
                    options.width = width;
                    options.height = height;
                }
                "--dump-dom" => options.dump_dom = true,
                "--dump-commands" => options.dump_commands = true,
                "--dump-ui" => options.dump_ui = true,
                "--window" => options.window = true,
                "--multi-process" => options.multi_process = true,
                "--gpu" => options.gpu = true,
                "--probe-gpu" => options.probe_gpu = true,
                "--render-child" => options.render_child = true,
                "--extensions-dir" => {
                    options.extensions_dir = next_value(&mut args, "--extensions-dir")?.into();
                }
                "--install-extension" => {
                    options.install_extension =
                        Some(next_value(&mut args, "--install-extension")?.into());
                }
                "--uninstall-extension" => {
                    options.uninstall_extension =
                        Some(next_value(&mut args, "--uninstall-extension")?);
                }
                "--list-extensions" => options.list_extensions = true,
                "--trusted-key" => {
                    let value = next_value(&mut args, "--trusted-key")?;
                    options.trusted_keys.push(parse_hex_key(&value)?);
                }
                "--allow-unpacked" => options.allow_unpacked = true,
                other => return Err(format!("unknown argument: {other}")),
            }
        }
        Ok(options)
    }
}

fn next_value(
    args: &mut std::iter::Peekable<impl Iterator<Item = String>>,
    flag: &str,
) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn parse_viewport(value: &str) -> Result<(u32, u32), String> {
    let (width, height) = value
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("invalid viewport '{value}', expected WxH"))?;
    let width: u32 = width
        .parse()
        .map_err(|_| format!("invalid viewport width in '{value}'"))?;
    let height: u32 = height
        .parse()
        .map_err(|_| format!("invalid viewport height in '{value}'"))?;
    if width == 0 || height == 0 {
        return Err("viewport dimensions must be greater than zero".to_owned());
    }
    Ok((width, height))
}

fn layout_stats(layout: &Layout) -> (usize, usize) {
    let mut lines = 0;
    let mut fragments = 0;
    if let Some(root) = &layout.root {
        count_box(root, &mut lines, &mut fragments);
    }
    (lines, fragments)
}

fn count_box(layout_box: &LayoutBox, lines: &mut usize, fragments: &mut usize) {
    for flow in &layout_box.flow {
        match flow {
            Flow::Block(child) => count_box(child, lines, fragments),
            Flow::Lines(line_boxes) => {
                for line in line_boxes {
                    *lines += 1;
                    *fragments += line.fragments.len();
                }
            }
        }
    }
}

fn dump_node(document: &Document, node: NodeId, depth: usize) {
    let indent = "  ".repeat(depth);
    match &document.node(node).data {
        NodeData::Document => println!("{indent}#document"),
        NodeData::Element {
            tag_name,
            attributes,
        } => {
            let attrs = if attributes.is_empty() {
                String::new()
            } else {
                let joined = attributes
                    .iter()
                    .map(|attribute| format!("{}={:?}", attribute.name, attribute.value))
                    .collect::<Vec<_>>()
                    .join(" ");
                format!(" {joined}")
            };
            println!("{indent}<{tag_name}{attrs}>");
        }
        NodeData::Text { data } => {
            let trimmed = data.trim();
            if !trimmed.is_empty() {
                println!("{indent}\"{trimmed}\"");
            }
        }
        NodeData::Comment { .. } => return,
    }
    for child in document.children(node) {
        dump_node(document, *child, depth + 1);
    }
}

fn describe_command(command: &PaintCommand) -> String {
    match command {
        PaintCommand::FillRect { rect, color } => format!(
            "FillRect  x={:.0} y={:.0} w={:.0} h={:.0} rgba=({},{},{},{})",
            rect.x, rect.y, rect.width, rect.height, color.r, color.g, color.b, color.a
        ),
        PaintCommand::FillText {
            x,
            baseline,
            text,
            color,
            font_size,
            bold,
        } => format!(
            "FillText  x={x:.0} baseline={baseline:.0} size={font_size:.0} bold={bold} rgba=({},{},{},{}) {:?}",
            color.r, color.g, color.b, color.a, text
        ),
        PaintCommand::ImagePlaceholder { rect } => format!(
            "Image     x={:.0} y={:.0} w={:.0} h={:.0}",
            rect.x, rect.y, rect.width, rect.height
        ),
    }
}
