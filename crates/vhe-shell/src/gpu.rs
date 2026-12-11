//! GPU presentation backend (Direct3D 11, Windows only).
//!
//! This module owns a real D3D11 device and swap chain bound to a window and
//! uploads the software surface into a GPU texture for presentation. The
//! software `StretchDIBits` path in [`crate::window`] remains the fallback when
//! no GPU device or swap chain can be created.
//!
//! All COM calls go through hand-written `#[repr(C)]` interface layouts; no
//! third-party bindings are used. The `d3d11` entry points are resolved from
//! `d3d11.dll` at runtime because the self-contained MinGW sysroot shipped with
//! the GNU toolchain does not provide `libd3d11.a`/`libdxgi.a` import
//! libraries.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr;
use std::sync::OnceLock;

use crate::surface::Damage;

/// Presentation backend selected at runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Direct3D11,
    Software,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Backend::Direct3D11 => "direct3d11",
            Backend::Software => "software",
        }
    }
}

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

const D3D11_SDK_VERSION: u32 = 7;

const D3D_DRIVER_TYPE_HARDWARE: u32 = 1;
const D3D_DRIVER_TYPE_WARP: u32 = 5;

const D3D_FEATURE_LEVEL_11_0: u32 = 0xB000;
const D3D_FEATURE_LEVEL_10_1: u32 = 0xA100;
const D3D_FEATURE_LEVEL_10_0: u32 = 0xA000;

const FEATURE_LEVELS: [u32; 3] = [
    D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_10_0,
];

const DXGI_FORMAT_B8G8R8A8_UNORM: u32 = 87;
const DXGI_USAGE_RENDER_TARGET_OUTPUT: u32 = 0x20;

const D3D11_USAGE_DEFAULT: u32 = 0;
#[cfg(test)]
const D3D11_USAGE_STAGING: u32 = 3;
#[cfg(test)]
const D3D11_CPU_ACCESS_READ: u32 = 0x20_000;
#[cfg(test)]
const D3D11_MAP_READ: u32 = 1;

const DXGI_ERROR_DEVICE_REMOVED: i32 = 0x887A_0005u32 as i32;
const DXGI_ERROR_DEVICE_HUNG: i32 = 0x887A_0006u32 as i32;
const DXGI_ERROR_DEVICE_RESET: i32 = 0x887A_0007u32 as i32;
const DXGI_ERROR_DRIVER_INTERNAL_ERROR: i32 = 0x887A_0020u32 as i32;

type HResult = i32;

fn hresult_error(operation: &str, code: HResult) -> String {
    format!("{operation} failed (HRESULT 0x{:08X})", code as u32)
}

fn feature_level_name(level: u32) -> &'static str {
    match level {
        D3D_FEATURE_LEVEL_11_0 => "11_0",
        D3D_FEATURE_LEVEL_10_1 => "10_1",
        D3D_FEATURE_LEVEL_10_0 => "10_0",
        0x9300 => "9_3",
        _ => "unknown",
    }
}

// ---------------------------------------------------------------------------
// COM plumbing
// ---------------------------------------------------------------------------

type QueryInterfaceFn =
    unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult;
type AddRefFn = unsafe extern "system" fn(*mut c_void) -> u32;
type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const fn guid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Guid {
    Guid {
        data1,
        data2,
        data3,
        data4,
    }
}

/// Interface identifiers from the Windows SDK. Only the texture IID is needed
/// for the presentation path; the rest are kept for diagnostics and future
/// queries and must stay byte-exact if they are ever passed to COM.
mod iids {
    #![allow(dead_code)]

    use super::{Guid, guid};

    pub(super) const DEVICE: Guid = guid(
        0xDB6F_6DDB,
        0xAC77,
        0x4E88,
        [0x82, 0x53, 0x81, 0x9D, 0xF9, 0xBB, 0xF1, 0x40],
    );
    pub(super) const DEVICE_CONTEXT: Guid = guid(
        0xC0BF_A96C,
        0xE089,
        0x44FB,
        [0x8E, 0xAF, 0x26, 0xF8, 0x79, 0x61, 0x90, 0xDA],
    );
    pub(super) const TEXTURE_2D: Guid = guid(
        0x6F15_AAF2,
        0xD208,
        0x4E89,
        [0x9A, 0xB4, 0x48, 0x95, 0x35, 0xD3, 0x4F, 0x9C],
    );
    pub(super) const RENDER_TARGET_VIEW: Guid = guid(
        0xDFDB_A067,
        0x0B8D,
        0x4865,
        [0x87, 0x5B, 0xD7, 0xB4, 0x51, 0x6C, 0xC1, 0x64],
    );
    pub(super) const SWAP_CHAIN: Guid = guid(
        0x310D_36A0,
        0xD2E7,
        0x4C0A,
        [0xAA, 0x04, 0x6A, 0x9D, 0x23, 0xB8, 0x88, 0x6A],
    );
}

#[repr(C)]
struct ComVtable {
    query_interface: QueryInterfaceFn,
    add_ref: AddRefFn,
    release: ReleaseFn,
}

#[repr(C)]
struct ComHeader {
    vtable: *const ComVtable,
}

/// Releases a COM reference if `object` is non-null.
unsafe fn com_release(object: *mut c_void) {
    if object.is_null() {
        return;
    }
    let header = object.cast::<ComHeader>();
    let vtable = unsafe { (*header).vtable };
    let release = unsafe { (*vtable).release };
    unsafe { release(object) };
}

// ---------------------------------------------------------------------------
// D3D11 / DXGI structures
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy)]
struct DxgiRational {
    numerator: u32,
    denominator: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DxgiModeDesc {
    width: u32,
    height: u32,
    refresh_rate: DxgiRational,
    format: u32,
    scanline_order: u32,
    scaling: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DxgiSampleDesc {
    count: u32,
    quality: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DxgiSwapChainDesc {
    buffer_desc: DxgiModeDesc,
    sample_desc: DxgiSampleDesc,
    buffer_usage: u32,
    buffer_count: u32,
    output_window: isize,
    windowed: i32,
    swap_effect: u32,
    flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct D3d11Texture2DDesc {
    width: u32,
    height: u32,
    mip_levels: u32,
    array_size: u32,
    format: u32,
    sample_desc: DxgiSampleDesc,
    usage: u32,
    bind_flags: u32,
    cpu_access_flags: u32,
    misc_flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct D3d11SubresourceData {
    sys_mem: *const c_void,
    sys_mem_pitch: u32,
    sys_mem_slice_pitch: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct D3d11MappedSubresource {
    data: *mut c_void,
    row_pitch: u32,
    depth_pitch: u32,
}

/// `D3D11_BOX`: the destination sub-rectangle for a partial texture upload.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct D3d11Box {
    left: u32,
    top: u32,
    front: u32,
    right: u32,
    bottom: u32,
    back: u32,
}

impl D3d11Box {
    /// Box covering `region` in a single-slice (depth 1) texture.
    fn for_region(region: Damage) -> Self {
        Self {
            left: region.x,
            top: region.y,
            front: 0,
            right: region.x + region.width,
            bottom: region.y + region.height,
            back: 1,
        }
    }
}

// ---------------------------------------------------------------------------
// Interface layouts (only the methods used below are typed)
// ---------------------------------------------------------------------------

#[repr(C)]
struct D3d11Device {
    vtable: *const D3d11DeviceVtable,
}

type CreateTexture2DFn = unsafe extern "system" fn(
    *mut c_void,
    *const D3d11Texture2DDesc,
    *const D3d11SubresourceData,
    *mut *mut c_void,
) -> HResult;
type CreateRenderTargetViewFn =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *const c_void, *mut *mut c_void) -> HResult;
type GetDeviceRemovedReasonFn = unsafe extern "system" fn(*mut c_void) -> HResult;

#[repr(C)]
struct D3d11DeviceVtable {
    query_interface: QueryInterfaceFn,
    add_ref: AddRefFn,
    release: ReleaseFn,
    create_buffer: *const c_void,
    create_texture_1d: *const c_void,
    create_texture_2d: CreateTexture2DFn, // slot 5
    create_texture_3d: *const c_void,
    create_shader_resource_view: *const c_void,
    create_unordered_access_view: *const c_void,
    create_render_target_view: CreateRenderTargetViewFn, // slot 9
    create_depth_stencil_view: *const c_void,
    create_input_layout: *const c_void,
    create_vertex_shader: *const c_void,
    create_geometry_shader: *const c_void,
    create_geometry_shader_with_stream_output: *const c_void,
    create_pixel_shader: *const c_void,
    create_hull_shader: *const c_void,
    create_domain_shader: *const c_void,
    create_compute_shader: *const c_void,
    create_class_linkage: *const c_void,
    create_blend_state: *const c_void,
    create_depth_stencil_state: *const c_void,
    create_rasterizer_state: *const c_void,
    create_sampler_state: *const c_void,
    create_query: *const c_void,
    create_predicate: *const c_void,
    create_counter: *const c_void,
    create_deferred_context: *const c_void,
    open_shared_resource: *const c_void,
    check_format_support: *const c_void,
    check_multisample_quality_levels: *const c_void,
    check_counter_info: *const c_void,
    check_counter: *const c_void,
    check_feature_support: *const c_void,
    get_private_data: *const c_void,
    set_private_data: *const c_void,
    set_private_data_interface: *const c_void,
    get_feature_level: *const c_void,
    get_creation_flags: *const c_void,
    get_device_removed_reason: GetDeviceRemovedReasonFn, // slot 39
    get_immediate_context: *const c_void,                // slot 40
}

const _: () = {
    assert!(size_of::<D3d11DeviceVtable>() == 41 * size_of::<*const c_void>());
};

#[repr(C)]
struct D3d11DeviceContext {
    vtable: *const D3d11DeviceContextVtable,
}

type MapFn = unsafe extern "system" fn(
    *mut c_void,
    *mut c_void,
    u32,
    u32,
    u32,
    *mut D3d11MappedSubresource,
) -> HResult;
type UnmapFn = unsafe extern "system" fn(*mut c_void, *mut c_void, u32);
type CopyResourceFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void);
type UpdateSubresourceFn = unsafe extern "system" fn(
    *mut c_void,
    *mut c_void,
    u32,
    *const c_void,
    *const c_void,
    u32,
    u32,
);

#[repr(C)]
struct D3d11DeviceContextVtable {
    query_interface: QueryInterfaceFn,
    add_ref: AddRefFn,
    release: ReleaseFn,
    get_device: *const c_void,
    get_private_data: *const c_void,
    set_private_data: *const c_void,
    set_private_data_interface: *const c_void,
    vs_set_constant_buffers: *const c_void, // slot 7
    ps_set_shader_resources: *const c_void,
    ps_set_shader: *const c_void,
    ps_set_samplers: *const c_void,
    vs_set_shader: *const c_void,
    draw_indexed: *const c_void,
    draw: *const c_void,
    map: MapFn,     // slot 14
    unmap: UnmapFn, // slot 15
    ps_set_constant_buffers: *const c_void,
    ia_set_input_layout: *const c_void,
    ia_set_vertex_buffers: *const c_void,
    ia_set_index_buffer: *const c_void,
    draw_indexed_instanced: *const c_void,
    draw_instanced: *const c_void,
    gs_set_constant_buffers: *const c_void,
    gs_set_shader: *const c_void,
    ia_set_primitive_topology: *const c_void,
    vs_set_shader_resources: *const c_void,
    vs_set_samplers: *const c_void,
    begin: *const c_void,
    end: *const c_void,
    get_data: *const c_void,
    set_predication: *const c_void,
    gs_set_shader_resources: *const c_void,
    gs_set_samplers: *const c_void,
    om_set_render_targets: *const c_void,
    om_set_render_targets_and_unordered_access_views: *const c_void,
    om_set_blend_state: *const c_void,
    om_set_depth_stencil_state: *const c_void,
    so_set_targets: *const c_void,
    draw_auto: *const c_void,
    draw_indexed_instanced_indirect: *const c_void,
    draw_instanced_indirect: *const c_void,
    dispatch: *const c_void,
    dispatch_indirect: *const c_void,
    rs_set_state: *const c_void,
    rs_set_viewports: *const c_void,
    rs_set_scissor_rects: *const c_void,
    copy_subresource_region: *const c_void,
    copy_resource: CopyResourceFn,           // slot 47
    update_subresource: UpdateSubresourceFn, // slot 48
}

const _: () = {
    assert!(size_of::<D3d11DeviceContextVtable>() == 49 * size_of::<*const c_void>());
};

#[repr(C)]
struct DxgiSwapChain {
    vtable: *const DxgiSwapChainVtable,
}

type PresentFn = unsafe extern "system" fn(*mut c_void, u32, u32) -> HResult;
type GetBufferFn =
    unsafe extern "system" fn(*mut c_void, u32, *const Guid, *mut *mut c_void) -> HResult;
type ResizeBuffersFn = unsafe extern "system" fn(*mut c_void, u32, u32, u32, u32, u32) -> HResult;

#[repr(C)]
struct DxgiSwapChainVtable {
    query_interface: QueryInterfaceFn,
    add_ref: AddRefFn,
    release: ReleaseFn,
    set_private_data: *const c_void,
    set_private_data_interface: *const c_void,
    get_private_data: *const c_void,
    get_parent: *const c_void,
    get_device: *const c_void,
    present: PresentFn,      // slot 8
    get_buffer: GetBufferFn, // slot 9
    set_fullscreen_state: *const c_void,
    get_fullscreen_state: *const c_void,
    get_desc: *const c_void,
    resize_buffers: ResizeBuffersFn, // slot 13
}

const _: () = {
    assert!(size_of::<DxgiSwapChainVtable>() == 14 * size_of::<*const c_void>());
};

unsafe fn device_vtable(device: *mut c_void) -> *const D3d11DeviceVtable {
    unsafe { (*device.cast::<D3d11Device>()).vtable }
}

unsafe fn context_vtable(context: *mut c_void) -> *const D3d11DeviceContextVtable {
    unsafe { (*context.cast::<D3d11DeviceContext>()).vtable }
}

unsafe fn swap_chain_vtable(swap_chain: *mut c_void) -> *const DxgiSwapChainVtable {
    unsafe { (*swap_chain.cast::<DxgiSwapChain>()).vtable }
}

// ---------------------------------------------------------------------------
// Runtime loading of d3d11.dll
// ---------------------------------------------------------------------------

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryA(name: *const u8) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *const c_void;
    fn GetLastError() -> u32;
}

type CreateDeviceFn = unsafe extern "system" fn(
    *mut c_void,
    u32,
    *mut c_void,
    u32,
    *const u32,
    u32,
    u32,
    *mut *mut c_void,
    *mut u32,
    *mut *mut c_void,
) -> HResult;

type CreateDeviceAndSwapChainFn = unsafe extern "system" fn(
    *mut c_void,
    u32,
    *mut c_void,
    u32,
    *const u32,
    u32,
    u32,
    *const DxgiSwapChainDesc,
    *mut *mut c_void,
    *mut *mut c_void,
    *mut u32,
    *mut *mut c_void,
) -> HResult;

struct D3d11Api {
    create_device: CreateDeviceFn,
    create_device_and_swap_chain: CreateDeviceAndSwapChainFn,
}

static D3D11_API: OnceLock<Result<D3d11Api, String>> = OnceLock::new();

fn d3d11_api() -> Result<&'static D3d11Api, String> {
    D3D11_API
        .get_or_init(load_d3d11_api)
        .as_ref()
        .map_err(Clone::clone)
}

fn load_d3d11_api() -> Result<D3d11Api, String> {
    // The module is intentionally never unloaded: the created COM objects keep
    // using code from d3d11.dll for as long as the process lives.
    let module = unsafe { LoadLibraryA(c"d3d11.dll".as_ptr().cast::<u8>()) };
    if module.is_null() {
        let code = unsafe { GetLastError() };
        return Err(format!(
            "LoadLibraryA(\"d3d11.dll\") failed (Win32 error {code})"
        ));
    }

    unsafe {
        let create_device: CreateDeviceFn =
            std::mem::transmute(load_proc(module, b"D3D11CreateDevice\0")?);
        let create_device_and_swap_chain: CreateDeviceAndSwapChainFn =
            std::mem::transmute(load_proc(module, b"D3D11CreateDeviceAndSwapChain\0")?);
        Ok(D3d11Api {
            create_device,
            create_device_and_swap_chain,
        })
    }
}

unsafe fn load_proc(module: *mut c_void, name: &[u8]) -> Result<*const c_void, String> {
    let address = unsafe { GetProcAddress(module, name.as_ptr()) };
    if address.is_null() {
        let printable = String::from_utf8_lossy(&name[..name.len().saturating_sub(1)]);
        return Err(format!("d3d11.dll does not export {printable}"));
    }
    Ok(address)
}

// ---------------------------------------------------------------------------
// Device creation helpers
// ---------------------------------------------------------------------------

unsafe fn create_device(
    api: &D3d11Api,
    driver_type: u32,
) -> Result<(*mut c_void, *mut c_void, u32), String> {
    let mut device: *mut c_void = ptr::null_mut();
    let mut context: *mut c_void = ptr::null_mut();
    let mut feature_level = 0u32;
    let hr = unsafe {
        (api.create_device)(
            ptr::null_mut(),
            driver_type,
            ptr::null_mut(),
            0,
            FEATURE_LEVELS.as_ptr(),
            FEATURE_LEVELS.len() as u32,
            D3D11_SDK_VERSION,
            &mut device,
            &mut feature_level,
            &mut context,
        )
    };
    if hr < 0 {
        unsafe {
            com_release(context);
            com_release(device);
        }
        return Err(hresult_error("D3D11CreateDevice", hr));
    }
    if device.is_null() || context.is_null() {
        unsafe {
            com_release(context);
            com_release(device);
        }
        return Err("D3D11CreateDevice returned null interfaces".to_owned());
    }
    Ok((device, context, feature_level))
}

fn is_device_lost(code: HResult) -> bool {
    matches!(
        code,
        DXGI_ERROR_DEVICE_REMOVED
            | DXGI_ERROR_DEVICE_HUNG
            | DXGI_ERROR_DEVICE_RESET
            | DXGI_ERROR_DRIVER_INTERNAL_ERROR
    )
}

// ---------------------------------------------------------------------------
// Presenter
// ---------------------------------------------------------------------------

/// A GPU presenter bound to a window handle (`HWND` as `isize`).
pub struct GpuPresenter {
    device: *mut c_void,
    context: *mut c_void,
    swap_chain: *mut c_void,
    back_buffer: *mut c_void,
    render_target: *mut c_void,
    texture: *mut c_void,
    width: u32,
    height: u32,
}

impl GpuPresenter {
    /// Creates a D3D11 device and swap chain for `hwnd`.
    pub fn new(hwnd: isize) -> Result<Self, String> {
        if hwnd == 0 {
            return Err("GpuPresenter::new requires a valid window handle".to_owned());
        }
        let api = d3d11_api()?;

        let mut desc: DxgiSwapChainDesc = unsafe { zeroed() };
        desc.buffer_desc.width = 0;
        desc.buffer_desc.height = 0;
        desc.buffer_desc.refresh_rate.numerator = 0;
        desc.buffer_desc.refresh_rate.denominator = 1;
        desc.buffer_desc.format = DXGI_FORMAT_B8G8R8A8_UNORM;
        desc.buffer_desc.scanline_order = 0;
        desc.buffer_desc.scaling = 0;
        desc.sample_desc.count = 1;
        desc.sample_desc.quality = 0;
        desc.buffer_usage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
        desc.buffer_count = 2;
        desc.output_window = hwnd;
        desc.windowed = 1;
        desc.swap_effect = 0;
        desc.flags = 0;

        let mut last_error = String::new();
        for driver_type in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
            let mut swap_chain: *mut c_void = ptr::null_mut();
            let mut device: *mut c_void = ptr::null_mut();
            let mut context: *mut c_void = ptr::null_mut();
            let hr = unsafe {
                (api.create_device_and_swap_chain)(
                    ptr::null_mut(),
                    driver_type,
                    ptr::null_mut(),
                    0,
                    FEATURE_LEVELS.as_ptr(),
                    FEATURE_LEVELS.len() as u32,
                    D3D11_SDK_VERSION,
                    &desc,
                    &mut swap_chain,
                    &mut device,
                    ptr::null_mut(),
                    &mut context,
                )
            };
            if hr >= 0 && !swap_chain.is_null() && !device.is_null() && !context.is_null() {
                let mut presenter = Self {
                    device,
                    context,
                    swap_chain,
                    back_buffer: ptr::null_mut(),
                    render_target: ptr::null_mut(),
                    texture: ptr::null_mut(),
                    width: 0,
                    height: 0,
                };
                // `Drop` releases everything if creating the first view fails.
                unsafe { presenter.create_back_buffer_view()? };
                return Ok(presenter);
            }
            unsafe {
                com_release(context);
                com_release(device);
                com_release(swap_chain);
            }
            last_error = if hr < 0 {
                hresult_error("D3D11CreateDeviceAndSwapChain", hr)
            } else {
                "D3D11CreateDeviceAndSwapChain returned null interfaces".to_owned()
            };
        }
        Err(format!(
            "could not create a Direct3D 11 swap chain: {last_error}"
        ))
    }

    /// Uploads BGRA pixels to the GPU and presents them.
    pub fn present(&mut self, pixels: &[u8], width: u32, height: u32) -> Result<(), String> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|count| count.checked_mul(4))
            .ok_or_else(|| format!("frame size {width}x{height} overflows usize"))?;
        if pixels.len() != expected {
            return Err(format!(
                "frame holds {} bytes but {width}x{height} needs {expected}",
                pixels.len()
            ));
        }
        if width == 0 || height == 0 {
            return Ok(());
        }

        if self.texture.is_null() || width != self.width || height != self.height {
            unsafe { self.resize_buffers(width, height)? };
        }

        let context = self.context;
        let vtable = unsafe { context_vtable(context) };
        let row_pitch = width * 4;
        unsafe {
            ((*vtable).update_subresource)(
                context,
                self.texture,
                0,
                ptr::null(),
                pixels.as_ptr().cast(),
                row_pitch,
                0,
            );
            ((*vtable).copy_resource)(context, self.back_buffer, self.texture);
        }

        let swap_chain = self.swap_chain;
        let swap_vtable = unsafe { swap_chain_vtable(swap_chain) };
        let hr = unsafe { ((*swap_vtable).present)(swap_chain, 1, 0) };
        if hr < 0 {
            return Err(self.present_failure(hr));
        }
        Ok(())
    }

    /// Uploads a tightly packed BGRA `region` of a `width` x `height` frame
    /// into the matching sub-rectangle of the GPU texture, then presents.
    ///
    /// The upload rectangle is passed to `UpdateSubresource` as a `D3D11_BOX`,
    /// so only the damaged texels travel over PCIe. The whole back buffer is
    /// still copied and presented, which keeps the swap chain semantics
    /// unchanged. When the texture has not been created for this size yet the
    /// call fails so the caller can perform one full-frame upload instead.
    pub fn present_region(
        &mut self,
        pixels: &[u8],
        width: u32,
        height: u32,
        region: Damage,
    ) -> Result<(), String> {
        let Some(region) = region.clamp_to(width, height) else {
            return Ok(());
        };
        let expected = (region.width as usize)
            .checked_mul(region.height as usize)
            .and_then(|count| count.checked_mul(4))
            .ok_or_else(|| {
                format!(
                    "dirty region {}x{} overflows usize",
                    region.width, region.height
                )
            })?;
        if pixels.len() != expected {
            return Err(format!(
                "dirty region holds {} bytes but {}x{} needs {expected}",
                pixels.len(),
                region.width,
                region.height
            ));
        }
        if region.width == 0 || region.height == 0 {
            return Ok(());
        }
        if self.texture.is_null() || width != self.width || height != self.height {
            return Err(format!(
                "GPU texture is {}x{} but the frame is {width}x{height}; full upload required",
                self.width, self.height
            ));
        }

        let context = self.context;
        let vtable = unsafe { context_vtable(context) };
        let row_pitch = region.width * 4;
        let dst_box = D3d11Box::for_region(region);
        unsafe {
            ((*vtable).update_subresource)(
                context,
                self.texture,
                0,
                (&dst_box as *const D3d11Box).cast(),
                pixels.as_ptr().cast(),
                row_pitch,
                0,
            );
            ((*vtable).copy_resource)(context, self.back_buffer, self.texture);
        }

        let swap_chain = self.swap_chain;
        let swap_vtable = unsafe { swap_chain_vtable(swap_chain) };
        let hr = unsafe { ((*swap_vtable).present)(swap_chain, 1, 0) };
        if hr < 0 {
            return Err(self.present_failure(hr));
        }
        Ok(())
    }

    /// Backend that this presenter drives.
    pub fn backend(&self) -> Backend {
        Backend::Direct3D11
    }

    /// Whether presentation goes through the Direct3D 11 path.
    pub fn is_gpu(&self) -> bool {
        true
    }

    /// Probes GPU availability without a window.
    pub fn probe() -> Result<String, String> {
        let api = d3d11_api()?;
        let mut last_error = String::new();
        for (driver_type, label) in [
            (D3D_DRIVER_TYPE_HARDWARE, "hardware"),
            (D3D_DRIVER_TYPE_WARP, "warp"),
        ] {
            match unsafe { create_device(api, driver_type) } {
                Ok((device, context, feature_level)) => {
                    let description = format!(
                        "direct3d11 ({label}, feature level {})",
                        feature_level_name(feature_level)
                    );
                    unsafe {
                        com_release(context);
                        com_release(device);
                    }
                    return Ok(description);
                }
                Err(error) => last_error = error,
            }
        }
        Err(format!("no Direct3D 11 device available: {last_error}"))
    }

    /// Fetches the current swap chain buffer and creates its render target view.
    ///
    /// Callers must make sure no previous references to the back buffer are held;
    /// this is guaranteed by [`Self::release_size_dependent`].
    unsafe fn create_back_buffer_view(&mut self) -> Result<(), String> {
        let swap_chain = self.swap_chain;
        let swap_vtable = unsafe { swap_chain_vtable(swap_chain) };
        let mut back_buffer: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            ((*swap_vtable).get_buffer)(swap_chain, 0, &iids::TEXTURE_2D, &mut back_buffer)
        };
        if hr < 0 {
            return Err(hresult_error("IDXGISwapChain::GetBuffer", hr));
        }

        let device = self.device;
        let device_vtable = unsafe { device_vtable(device) };
        let mut render_target: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            ((*device_vtable).create_render_target_view)(
                device,
                back_buffer,
                ptr::null(),
                &mut render_target,
            )
        };
        if hr < 0 {
            unsafe { com_release(back_buffer) };
            return Err(hresult_error("ID3D11Device::CreateRenderTargetView", hr));
        }

        self.back_buffer = back_buffer;
        self.render_target = render_target;
        Ok(())
    }

    unsafe fn release_size_dependent(&mut self) {
        unsafe {
            com_release(self.texture);
            com_release(self.render_target);
            com_release(self.back_buffer);
        }
        self.texture = ptr::null_mut();
        self.render_target = ptr::null_mut();
        self.back_buffer = ptr::null_mut();
    }

    /// Rebuilds the swap chain buffers and the upload texture for a new size.
    unsafe fn resize_buffers(&mut self, width: u32, height: u32) -> Result<(), String> {
        unsafe { self.release_size_dependent() };

        let swap_chain = self.swap_chain;
        let swap_vtable = unsafe { swap_chain_vtable(swap_chain) };
        let hr = unsafe {
            ((*swap_vtable).resize_buffers)(
                swap_chain,
                2,
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                0,
            )
        };
        if hr < 0 {
            return Err(hresult_error("IDXGISwapChain::ResizeBuffers", hr));
        }
        unsafe { self.create_back_buffer_view()? };

        let desc = D3d11Texture2DDesc {
            width,
            height,
            mip_levels: 1,
            array_size: 1,
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            sample_desc: DxgiSampleDesc {
                count: 1,
                quality: 0,
            },
            usage: D3D11_USAGE_DEFAULT,
            bind_flags: 0,
            cpu_access_flags: 0,
            misc_flags: 0,
        };
        let device = self.device;
        let device_vtable = unsafe { device_vtable(device) };
        let mut texture: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            ((*device_vtable).create_texture_2d)(device, &desc, ptr::null(), &mut texture)
        };
        if hr < 0 {
            return Err(hresult_error("ID3D11Device::CreateTexture2D", hr));
        }

        self.texture = texture;
        self.width = width;
        self.height = height;
        Ok(())
    }

    fn present_failure(&self, code: HResult) -> String {
        let mut message = hresult_error("IDXGISwapChain::Present", code);
        if is_device_lost(code) && !self.device.is_null() {
            let device = self.device;
            let reason = unsafe { ((*device_vtable(device)).get_device_removed_reason)(device) };
            message.push_str(&format!("; device removed reason 0x{:08X}", reason as u32));
        }
        message
    }
}

impl Drop for GpuPresenter {
    fn drop(&mut self) {
        unsafe {
            com_release(self.texture);
            com_release(self.render_target);
            com_release(self.back_buffer);
            com_release(self.swap_chain);
            com_release(self.context);
            com_release(self.device);
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Copies a known 4x4 BGRA texture through a real D3D11 device and reads it
    /// back from a staging texture. Skipped when no device can be created.
    #[test]
    fn gpu_device_can_copy_a_texture() {
        if let Err(error) = GpuPresenter::probe() {
            eprintln!("skipping gpu_device_can_copy_a_texture: {error}");
            return;
        }
        unsafe { copy_texture_on_device() };
    }

    unsafe fn copy_texture_on_device() {
        let api = d3d11_api().expect("probe succeeded, so d3d11.dll must load");
        let (device, context, _) = unsafe {
            create_device(api, D3D_DRIVER_TYPE_HARDWARE)
                .or_else(|_| create_device(api, D3D_DRIVER_TYPE_WARP))
                .expect("probe succeeded, so a device must be creatable")
        };

        let mut pixels = [0u8; 4 * 4 * 4];
        for (index, byte) in pixels.iter_mut().enumerate() {
            *byte = (index as u8).wrapping_mul(7).wrapping_add(3);
        }

        let mut source_desc: D3d11Texture2DDesc = unsafe { zeroed() };
        source_desc.width = 4;
        source_desc.height = 4;
        source_desc.mip_levels = 1;
        source_desc.array_size = 1;
        source_desc.format = DXGI_FORMAT_B8G8R8A8_UNORM;
        source_desc.sample_desc.count = 1;
        source_desc.usage = D3D11_USAGE_DEFAULT;

        let initial = D3d11SubresourceData {
            sys_mem: pixels.as_ptr().cast(),
            sys_mem_pitch: 4 * 4,
            sys_mem_slice_pitch: 0,
        };
        let mut source: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            ((*device_vtable(device)).create_texture_2d)(
                device,
                &source_desc,
                &initial,
                &mut source,
            )
        };
        assert!(hr >= 0, "{}", hresult_error("CreateTexture2D(source)", hr));
        assert!(!source.is_null());

        let mut staging_desc = source_desc;
        staging_desc.usage = D3D11_USAGE_STAGING;
        staging_desc.bind_flags = 0;
        staging_desc.cpu_access_flags = D3D11_CPU_ACCESS_READ;
        let mut staging: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            ((*device_vtable(device)).create_texture_2d)(
                device,
                &staging_desc,
                ptr::null(),
                &mut staging,
            )
        };
        assert!(hr >= 0, "{}", hresult_error("CreateTexture2D(staging)", hr));
        assert!(!staging.is_null());

        let context_vtable = unsafe { context_vtable(context) };
        unsafe { ((*context_vtable).copy_resource)(context, staging, source) };

        let mut mapped: D3d11MappedSubresource = unsafe { zeroed() };
        let hr =
            unsafe { ((*context_vtable).map)(context, staging, 0, D3D11_MAP_READ, 0, &mut mapped) };
        assert!(hr >= 0, "{}", hresult_error("ID3D11DeviceContext::Map", hr));
        assert!(!mapped.data.is_null());

        let row_pitch = mapped.row_pitch as usize;
        let bytes = mapped.data.cast::<u8>();
        for y in 0..4usize {
            for x in 0..4usize {
                for channel in 0..4usize {
                    let expected = pixels[y * 16 + x * 4 + channel];
                    let actual = unsafe { *bytes.add(y * row_pitch + x * 4 + channel) };
                    assert_eq!(
                        actual, expected,
                        "pixel ({x}, {y}) channel {channel} differs after GPU copy"
                    );
                }
            }
        }

        unsafe {
            ((*context_vtable).unmap)(context, staging, 0);
            com_release(staging);
            com_release(source);
            com_release(context);
            com_release(device);
        }
    }

    #[test]
    fn dirty_region_maps_to_a_texture_box() {
        let region = Damage {
            x: 3,
            y: 4,
            width: 5,
            height: 6,
        }
        .clamp_to(10, 10)
        .unwrap();
        let dst = D3d11Box::for_region(region);
        assert_eq!(
            (
                dst.left, dst.top, dst.front, dst.right, dst.bottom, dst.back
            ),
            (3, 4, 0, 8, 10, 1)
        );

        // A region straddling the texture edge is clipped before boxing.
        let clipped = Damage {
            x: 6,
            y: 6,
            width: 8,
            height: 8,
        }
        .clamp_to(8, 8)
        .unwrap();
        let dst = D3d11Box::for_region(clipped);
        assert_eq!((dst.left, dst.top, dst.right, dst.bottom), (6, 6, 8, 8));
    }

    /// Uploads a 2x2 sub-rectangle into a 4x4 default texture and reads the
    /// whole texture back, proving only the boxed texels changed.
    #[test]
    fn gpu_device_updates_only_the_dirty_region() {
        if let Err(error) = GpuPresenter::probe() {
            eprintln!("skipping gpu_device_updates_only_the_dirty_region: {error}");
            return;
        }
        unsafe { update_region_on_device() };
    }

    unsafe fn update_region_on_device() {
        let api = d3d11_api().expect("probe succeeded, so d3d11.dll must load");
        let (device, context, _) = unsafe {
            create_device(api, D3D_DRIVER_TYPE_HARDWARE)
                .or_else(|_| create_device(api, D3D_DRIVER_TYPE_WARP))
                .expect("probe succeeded, so a device must be creatable")
        };

        let zeros = [0u8; 4 * 4 * 4];
        let mut texture_desc: D3d11Texture2DDesc = unsafe { zeroed() };
        texture_desc.width = 4;
        texture_desc.height = 4;
        texture_desc.mip_levels = 1;
        texture_desc.array_size = 1;
        texture_desc.format = DXGI_FORMAT_B8G8R8A8_UNORM;
        texture_desc.sample_desc.count = 1;
        texture_desc.usage = D3D11_USAGE_DEFAULT;
        let initial = D3d11SubresourceData {
            sys_mem: zeros.as_ptr().cast(),
            sys_mem_pitch: 4 * 4,
            sys_mem_slice_pitch: 0,
        };
        let mut texture: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            ((*device_vtable(device)).create_texture_2d)(
                device,
                &texture_desc,
                &initial,
                &mut texture,
            )
        };
        assert!(hr >= 0, "{}", hresult_error("CreateTexture2D(texture)", hr));

        let mut staging_desc = texture_desc;
        staging_desc.usage = D3D11_USAGE_STAGING;
        staging_desc.bind_flags = 0;
        staging_desc.cpu_access_flags = D3D11_CPU_ACCESS_READ;
        let mut staging: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            ((*device_vtable(device)).create_texture_2d)(
                device,
                &staging_desc,
                ptr::null(),
                &mut staging,
            )
        };
        assert!(hr >= 0, "{}", hresult_error("CreateTexture2D(staging)", hr));

        let patch = [0xABu8; 2 * 2 * 4];
        let region = Damage {
            x: 1,
            y: 1,
            width: 2,
            height: 2,
        };
        let dst_box = D3d11Box::for_region(region);
        let context_vtable = unsafe { context_vtable(context) };
        unsafe {
            ((*context_vtable).update_subresource)(
                context,
                texture,
                0,
                (&dst_box as *const D3d11Box).cast(),
                patch.as_ptr().cast(),
                2 * 4,
                0,
            );
            ((*context_vtable).copy_resource)(context, staging, texture);
        }

        let mut mapped: D3d11MappedSubresource = unsafe { zeroed() };
        let hr =
            unsafe { ((*context_vtable).map)(context, staging, 0, D3D11_MAP_READ, 0, &mut mapped) };
        assert!(hr >= 0, "{}", hresult_error("ID3D11DeviceContext::Map", hr));
        let row_pitch = mapped.row_pitch as usize;
        let bytes = mapped.data.cast::<u8>();
        for y in 0..4usize {
            for x in 0..4usize {
                let inside = (1..3).contains(&x) && (1..3).contains(&y);
                let expected = if inside { 0xAB } else { 0 };
                for channel in 0..4usize {
                    let actual = unsafe { *bytes.add(y * row_pitch + x * 4 + channel) };
                    assert_eq!(
                        actual, expected,
                        "pixel ({x}, {y}) channel {channel} should be {expected:#04X}"
                    );
                }
            }
        }

        unsafe {
            ((*context_vtable).unmap)(context, staging, 0);
            com_release(staging);
            com_release(texture);
            com_release(context);
            com_release(device);
        }
    }
}
