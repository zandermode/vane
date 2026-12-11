//! Minimal Win32 window backend (Windows only).
//!
//! Creates a real top-level window, presents the software [`Surface`] through
//! `StretchDIBits`, and translates window messages into [`InputEvent`]s. The
//! event loop is polled by the caller, so no background thread is spawned.

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr;

use crate::gpu::{Backend, GpuPresenter};
use crate::input::{InputEvent, WM_CLOSE, WM_QUIT, from_windows_message};
use crate::surface::{Damage, Surface};

type Hwnd = *mut c_void;
type Hinstance = *mut c_void;
type Hdc = *mut c_void;
type WndProc = unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize;

const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const CS_HREDRAW_VREDRAW: u32 = 0x0003;
const SW_SHOW: i32 = 5;
const CW_USEDEFAULT: i32 = -2_147_483_648;
const PM_REMOVE: u32 = 0x0001;
const DIB_RGB_COLORS: u32 = 0;
const SRCCOPY: u32 = 0x00CC_0020;

#[repr(C)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct Msg {
    hwnd: Hwnd,
    message: u32,
    w_param: usize,
    l_param: isize,
    time: u32,
    point: Point,
    private: u32,
}

#[repr(C)]
struct WndClassW {
    style: u32,
    lpfn_wnd_proc: Option<WndProc>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: Hinstance,
    h_icon: *mut c_void,
    h_cursor: *mut c_void,
    hbr_background: *mut c_void,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
}

#[repr(C)]
struct BitmapInfoHeader {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

#[repr(C)]
struct RgbQuad {
    blue: u8,
    green: u8,
    red: u8,
    reserved: u8,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [RgbQuad; 1],
}

/// Destination rectangle for a DIB blit, in client pixels.
struct TargetRect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const WndClassW) -> u16;
    fn UnregisterClassW(name: *const u16, instance: Hinstance) -> i32;
    fn CreateWindowExW(
        ex_style: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Hwnd,
        menu: *mut c_void,
        instance: Hinstance,
        param: *mut c_void,
    ) -> Hwnd;
    fn DefWindowProcW(hwnd: Hwnd, message: u32, w_param: usize, l_param: isize) -> isize;
    fn DestroyWindow(hwnd: Hwnd) -> i32;
    fn ShowWindow(hwnd: Hwnd, command: i32) -> i32;
    fn UpdateWindow(hwnd: Hwnd) -> i32;
    fn PeekMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32, remove: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn PostQuitMessage(code: i32);
    fn GetClientRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
    fn GetDC(hwnd: Hwnd) -> Hdc;
    fn ReleaseDC(hwnd: Hwnd, hdc: Hdc) -> i32;
    fn GetModuleHandleW(name: *const u16) -> Hinstance;
    fn LoadCursorW(instance: Hinstance, name: *const u16) -> *mut c_void;
    fn SetProcessDPIAware() -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn StretchDIBits(
        hdc: Hdc,
        x_dest: i32,
        y_dest: i32,
        w_dest: i32,
        h_dest: i32,
        x_src: i32,
        y_src: i32,
        w_src: i32,
        h_src: i32,
        bits: *const c_void,
        info: *const BitmapInfo,
        usage: u32,
        rop: u32,
    ) -> i32;
}

thread_local! {
    static EVENTS: RefCell<Vec<InputEvent>> = const { RefCell::new(Vec::new()) };
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn window_proc(
    hwnd: Hwnd,
    message: u32,
    w_param: usize,
    l_param: isize,
) -> isize {
    if let Some(event) = from_windows_message(message, w_param as u64, l_param as i64) {
        EVENTS.with(|events| events.borrow_mut().push(event));
    }
    if message == WM_CLOSE {
        unsafe { DestroyWindow(hwnd) };
        return 0;
    }
    if message == 0x0002 {
        // WM_DESTROY
        unsafe { PostQuitMessage(0) };
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, message, w_param, l_param) }
}

/// A live top-level window presenting a software surface.
pub struct Window {
    hwnd: Hwnd,
    instance: Hinstance,
    class_name: Vec<u16>,
    gpu: RefCell<Option<GpuPresenter>>,
}

impl Window {
    /// Opens a visible window with the given client size.
    pub fn open(title: &str, width: u32, height: u32) -> Result<Self, String> {
        unsafe {
            SetProcessDPIAware();
            let instance = GetModuleHandleW(ptr::null());
            let class_name = wide("VantheorBrowserWindow");
            let class = WndClassW {
                style: CS_HREDRAW_VREDRAW,
                lpfn_wnd_proc: Some(window_proc),
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance: instance,
                h_icon: ptr::null_mut(),
                h_cursor: LoadCursorW(ptr::null_mut(), 32512usize as *const u16),
                hbr_background: ptr::null_mut(),
                lpsz_menu_name: ptr::null(),
                lpsz_class_name: class_name.as_ptr(),
            };
            if RegisterClassW(&class) == 0 {
                return Err(format!(
                    "RegisterClassW failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let title = wide(title);
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                width as i32,
                height as i32,
                ptr::null_mut(),
                ptr::null_mut(),
                instance,
                ptr::null_mut(),
            );
            if hwnd.is_null() {
                let error = std::io::Error::last_os_error();
                let _ = UnregisterClassW(class_name.as_ptr(), instance);
                return Err(format!("CreateWindowExW failed: {error}"));
            }
            ShowWindow(hwnd, SW_SHOW);
            UpdateWindow(hwnd);
            Ok(Self {
                hwnd,
                instance,
                class_name,
                gpu: RefCell::new(None),
            })
        }
    }

    /// Native handle as an `isize`, usable by the GPU presenter.
    pub fn hwnd(&self) -> isize {
        self.hwnd as isize
    }

    /// Creates the Direct3D 11 presenter for this window.
    ///
    /// On failure the window keeps presenting through `StretchDIBits`, so a
    /// caller that treats this as optional can continue with the software path.
    pub fn enable_gpu(&mut self) -> Result<&'static str, String> {
        if self.gpu.borrow().is_some() {
            return Ok(Backend::Direct3D11.name());
        }
        let presenter = GpuPresenter::new(self.hwnd())?;
        *self.gpu.borrow_mut() = Some(presenter);
        Ok(Backend::Direct3D11.name())
    }

    /// Active presentation backend name.
    pub fn backend(&self) -> &'static str {
        if self.gpu.borrow().is_some() {
            Backend::Direct3D11.name()
        } else {
            Backend::Software.name()
        }
    }

    /// Current client area size in pixels.
    pub fn client_size(&self) -> (u32, u32) {
        let mut rect: Rect = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetClientRect(self.hwnd, &mut rect) };
        if ok == 0 {
            return (0, 0);
        }
        (
            (rect.right - rect.left).max(0) as u32,
            (rect.bottom - rect.top).max(0) as u32,
        )
    }

    /// Pumps the message queue and returns the events observed.
    pub fn poll_events(&self) -> Vec<InputEvent> {
        let mut msg: Msg = unsafe { std::mem::zeroed() };
        loop {
            let available = unsafe { PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) };
            if available == 0 {
                break;
            }
            if msg.message == WM_QUIT {
                EVENTS.with(|events| events.borrow_mut().push(InputEvent::Close));
                break;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut()))
    }

    /// Blits `surface` into the client area, stretching to the current size.
    pub fn present(&self, surface: &Surface) -> Result<(), String> {
        let pixels = surface.to_bgra();
        self.present_bgra(&pixels, surface.width(), surface.height())
    }

    /// Presents a tightly packed BGRA frame, through the GPU when enabled and
    /// otherwise through the software DIB path.
    pub fn present_bgra(&self, pixels: &[u8], width: u32, height: u32) -> Result<(), String> {
        let (client_width, client_height) = self.client_size();
        if width == 0 || height == 0 || client_width == 0 || client_height == 0 {
            return Ok(());
        }
        let expected = (width as usize) * (height as usize) * 4;
        if pixels.len() < expected {
            return Err(format!(
                "frame holds {} bytes but {width}x{height} needs {expected}",
                pixels.len()
            ));
        }
        if self.gpu.borrow().is_some() {
            let mut slot = self.gpu.borrow_mut();
            if let Some(presenter) = slot.as_mut() {
                match presenter.present(pixels, width, height) {
                    Ok(()) => return Ok(()),
                    // A lost device or failed resize falls back to software for
                    // the rest of the window lifetime.
                    Err(_) => *slot = None,
                }
            }
        }
        self.blit_dib(
            pixels,
            width,
            height,
            TargetRect {
                x: 0,
                y: 0,
                width: client_width as i32,
                height: client_height as i32,
            },
        )
    }

    /// Repaints only `damage`, scaled to the client area.
    ///
    /// The GPU path uploads just the damaged sub-rectangle into the texture
    /// (falling back to one full-frame upload when the texture size changed or
    /// the device was lost); the software path converts and blits the same
    /// rectangle.
    pub fn present_damage(&self, surface: &Surface, damage: Damage) -> Result<(), String> {
        let Some(region) = damage.clamp_to(surface.width(), surface.height()) else {
            return Ok(());
        };
        if self.gpu.borrow().is_some() {
            let mut slot = self.gpu.borrow_mut();
            if let Some(presenter) = slot.as_mut() {
                let pixels = surface.to_bgra_region(region);
                match presenter.present_region(&pixels, surface.width(), surface.height(), region) {
                    Ok(()) => return Ok(()),
                    Err(_) => {
                        // The texture is missing or stale: upload one full frame
                        // so the swap chain is coherent again.
                        let full = surface.to_bgra();
                        match presenter.present(&full, surface.width(), surface.height()) {
                            Ok(()) => return Ok(()),
                            Err(_) => *slot = None,
                        }
                    }
                }
            }
        }
        let (client_width, client_height) = self.client_size();
        if client_width == 0 || client_height == 0 {
            return Ok(());
        }
        let pixels = surface.to_bgra_region(region);
        let scale_x = f64::from(client_width) / f64::from(surface.width());
        let scale_y = f64::from(client_height) / f64::from(surface.height());
        let left = (f64::from(region.x) * scale_x).floor() as i32;
        let top = (f64::from(region.y) * scale_y).floor() as i32;
        let right = (f64::from(region.x + region.width) * scale_x).ceil() as i32;
        let bottom = (f64::from(region.y + region.height) * scale_y).ceil() as i32;
        self.blit_dib(
            &pixels,
            region.width,
            region.height,
            TargetRect {
                x: left,
                y: top,
                width: (right - left).max(1),
                height: (bottom - top).max(1),
            },
        )
    }

    fn blit_dib(
        &self,
        pixels: &[u8],
        source_width: u32,
        source_height: u32,
        target: TargetRect,
    ) -> Result<(), String> {
        let info = BitmapInfo {
            header: BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: source_width as i32,
                bi_height: -(source_height as i32),
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: 0,
                bi_size_image: pixels.len() as u32,
                bi_x_pels_per_meter: 0,
                bi_y_pels_per_meter: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            },
            colors: [RgbQuad {
                blue: 0,
                green: 0,
                red: 0,
                reserved: 0,
            }],
        };
        unsafe {
            let dc = GetDC(self.hwnd);
            if dc.is_null() {
                return Err("GetDC failed".to_string());
            }
            StretchDIBits(
                dc,
                target.x,
                target.y,
                target.width,
                target.height,
                0,
                0,
                source_width as i32,
                source_height as i32,
                pixels.as_ptr() as *const c_void,
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            ReleaseDC(self.hwnd, dc);
        }
        Ok(())
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
                self.hwnd = ptr::null_mut();
            }
            let _ = UnregisterClassW(self.class_name.as_ptr(), self.instance);
        }
    }
}
