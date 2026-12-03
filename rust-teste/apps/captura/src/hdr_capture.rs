//! Captura em scRGB antes de recortar os valores de HDR, com saída BGRA sRGB.
use std::mem::size_of;
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};

use comum::windows::core::{s, Error, Interface, Result};
use comum::windows::Graphics::Capture::*;
use comum::windows::Graphics::DirectX::DirectXPixelFormat;
use comum::windows::Win32::Devices::Display::*;
use comum::windows::Win32::Foundation::{BOOL, E_FAIL, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HWND, LPARAM, RECT};
use comum::windows::Win32::Graphics::Direct3D::{Fxc::*, ID3DBlob};
use comum::windows::Win32::Graphics::Direct3D11::*;
use comum::windows::Win32::Graphics::Dxgi::{Common::*, *};
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use comum::windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;

use crate::{capture_device, capture_item_interop, capture_pool, capture_supported};

pub(super) const FP16: DirectXPixelFormat = DirectXPixelFormat::R16G16B16A16Float;
pub(super) const BGRA8: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

#[derive(Clone, Copy)]
pub(super) struct Display {
    pub handle: HMONITOR,
    pub rect: RECT,
    pub white: Option<f32>,
}

#[derive(Clone)]
struct DisplayConfig {
    name: String,
    hdr: Option<bool>,
    advanced: bool,
    white: f32,
}

// O SDK do crate windows 0.58 antecede DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2.
#[repr(C)]
struct AdvancedColor2 {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    flags: u32,
    encoding: u32,
    bits_per_channel: u32,
    active_color_mode: u32,
}

fn display_configs() -> Vec<DisplayConfig> {
    unsafe {
        let paths = (0..3).find_map(|_| {
            let (mut pn, mut mn) = (0, 0);
            if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut pn, &mut mn) != ERROR_SUCCESS { return Some(Vec::new()); }
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); pn as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mn as usize];
            let result = QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut pn, paths.as_mut_ptr(), &mut mn, modes.as_mut_ptr(), None);
            if result == ERROR_INSUFFICIENT_BUFFER { return None; }
            if result != ERROR_SUCCESS { return Some(Vec::new()); }
            paths.truncate(pn as usize);
            Some(paths)
        }).unwrap_or_default();
        paths.iter().filter_map(|path| {
            let header = |kind, bytes, source| DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: kind, size: bytes,
                adapterId: if source { path.sourceInfo.adapterId } else { path.targetInfo.adapterId },
                id: if source { path.sourceInfo.id } else { path.targetInfo.id },
            };
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: header(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32, true),
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0 { return None; }
            let mut advanced = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
                header: header(DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32, false),
                ..Default::default()
            };
            let enabled = DisplayConfigGetDeviceInfo(&mut advanced.header) == 0 && advanced.Anonymous.value & 2 != 0;
            let mut mode = AdvancedColor2 {
                header: header(DISPLAYCONFIG_DEVICE_INFO_TYPE(15), size_of::<AdvancedColor2>() as u32, false),
                flags: 0, encoding: 0, bits_per_channel: 0, active_color_mode: 0,
            };
            let hdr = (DisplayConfigGetDeviceInfo(&mut mode.header) == 0).then_some(mode.active_color_mode == 2);
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
                header: header(DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32, false),
                ..Default::default()
            };
            let white = if DisplayConfigGetDeviceInfo(&mut white.header) == 0 && white.SDRWhiteLevel > 0 {
                (white.SDRWhiteLevel as f32 / 1_000.0).clamp(1.0, 12.5)
            } else {
                1.0
            };
            Some(DisplayConfig { name: comum::from_w(&source.viewGdiDeviceName), hdr, advanced: enabled, white })
        }).collect()
    }
}

fn pq_monitors() -> Vec<HMONITOR> {
    unsafe {
        let Ok(factory): Result<IDXGIFactory1> = CreateDXGIFactory1() else { return Vec::new() };
        (0..64).map_while(|i| factory.EnumAdapters1(i).ok()).flat_map(|adapter| {
            (0..32).map_while(move |i| adapter.EnumOutputs(i).ok())
        }).filter_map(|output| {
            let desc = output.cast::<IDXGIOutput6>().ok()?.GetDesc1().ok()?;
            (desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020).then_some(desc.Monitor)
        }).collect()
    }
}

pub(super) fn displays() -> Vec<Display> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let items = &mut *(data.0 as *mut Vec<(HMONITOR, RECT, String)>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(monitor, &mut info as *mut _ as *mut MONITORINFO).as_bool() {
            items.push((monitor, info.monitorInfo.rcMonitor, comum::from_w(&info.szDevice)));
        }
        BOOL(1)
    }
    let mut monitors = Vec::<(HMONITOR, RECT, String)>::new();
    unsafe { let _ = EnumDisplayMonitors(HDC::default(), None, Some(add), LPARAM((&mut monitors as *mut _) as isize)); }
    let modes = display_configs();
    let pq = pq_monitors();
    monitors.into_iter().map(|(handle, rect, name)| {
        let white = modes.iter().filter(|config| config.name.eq_ignore_ascii_case(&name)).find_map(|config| {
            // O modo moderno distingue HDR de WCG; em drivers antigos a bandeira
            // funciona inclusive quando o DXGI omite o espaço de cor da saída.
            config.hdr.unwrap_or(config.advanced || pq.contains(&handle)).then_some(config.white)
        }).or_else(|| {
            (!modes.iter().any(|config| config.name.eq_ignore_ascii_case(&name)) && pq.contains(&handle)).then_some(1.0)
        });
        Display { handle, rect, white }
    }).collect()
}

pub(super) fn window_monitor(window: HWND) -> HMONITOR {
    unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) }
}

pub(super) fn intersect(a: RECT, b: RECT) -> Option<RECT> {
    let r = RECT { left: a.left.max(b.left), top: a.top.max(b.top), right: a.right.min(b.right), bottom: a.bottom.min(b.bottom) };
    (r.right > r.left && r.bottom > r.top).then_some(r)
}

fn translate(r: RECT, x: i32, y: i32) -> RECT {
    RECT { left: r.left + x, right: r.right + x, top: r.top + y, bottom: r.bottom + y }
}

const SHADER: &[u8] = br#"
cbuffer Parameters : register(b0) {
    uint4 crop;  // origin xy, size zw
    uint4 dest;  // output size, preserve alpha
    float4 scale; // SDR white divided by the scRGB reference (80 nits)
};
Texture2D<float4> frame : register(t0);
Texture2D<uint> peak : register(t1);
RWTexture2D<uint> peak_out : register(u0);
RWTexture2D<unorm float4> output : register(u1);
groupshared uint group_peak;

float3 scene(float4 p) {
    float a = dest.z != 0 && p.a > 0.0 ? p.a : 1.0;
    return max(p.rgb, 0.0) / (scale.x * a);
}
[numthreads(8, 8, 1)]
void measure(uint3 i : SV_DispatchThreadID, uint local_id : SV_GroupIndex) {
    if (local_id == 0) group_peak = 0;
    GroupMemoryBarrierWithGroupSync();
    uint2 sampled = i.xy * 4 + 1;
    if (all(i.xy * 4 < crop.zw)) {
        float3 c = scene(frame.Load(int3(crop.xy + min(sampled, crop.zw - 1), 0)));
        float value = min(max(c.r, max(c.g, c.b)), 64.0);
        if (isfinite(value)) InterlockedMax(group_peak, asuint(value));
    }
    GroupMemoryBarrierWithGroupSync();
    if (local_id == 0) InterlockedMax(peak_out[uint2(0, 0)], group_peak);
}
float3 srgb(float3 x) {
    return lerp(12.92 * x, 1.055 * pow(x, 1.0 / 2.4) - 0.055, step(0.0031308, x));
}
[numthreads(16, 8, 1)]
void convert(uint3 i : SV_DispatchThreadID) {
    if (any(i.xy >= dest.xy)) return;
    uint2 sample_pos = min(i.xy * crop.zw / dest.xy, crop.zw - 1);
    float4 p = frame.Load(int3(crop.xy + sample_pos, 0));
    float3 c = scene(p);
    float value = max(c.r, max(c.g, c.b));
    // Keep SDR colors when there are no highlights; compress only the top end
    // in HDR scenes. Apply the same ratio to all three channels.
    float peak_value = max(asfloat(peak.Load(int3(0, 0, 0))), value);
    if (peak_value > 1.055 && value > 0.82) {
        float shoulder = (value - 0.82) / 0.18;
        float max_shoulder = (peak_value - 0.82) / 0.18;
        float mapped = 0.82 + 0.18 * (shoulder / (1.0 + shoulder)) / (max_shoulder / (1.0 + max_shoulder));
        c *= mapped / value;
    }
    float alpha = dest.z != 0 ? saturate(p.a) : 1.0;
    output[i.xy] = float4(srgb(saturate(c)).bgr * alpha, alpha);
}
"#;

#[repr(C)]
struct Parameters {
    crop: [u32; 4],
    dest: [u32; 4],
    scale: [f32; 4],
}

struct Output {
    size: (u32, u32),
    texture: ID3D11Texture2D,
    uav: ID3D11UnorderedAccessView,
    staging: ID3D11Texture2D,
}

pub(super) struct ToneMapper {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    measure: ID3D11ComputeShader,
    convert: ID3D11ComputeShader,
    params: ID3D11Buffer,
    peak_srv: ID3D11ShaderResourceView,
    peak_uav: ID3D11UnorderedAccessView,
    input: Option<((u32, u32), ID3D11Texture2D, ID3D11ShaderResourceView)>,
    output: Option<Output>,
}

unsafe fn compile(device: &ID3D11Device, measure: bool) -> Result<ID3D11ComputeShader> {
    static MEASURE: OnceLock<Result<Vec<u8>>> = OnceLock::new();
    static CONVERT: OnceLock<Result<Vec<u8>>> = OnceLock::new();
    let (entry, cache) = if measure { (s!("measure"), &MEASURE) } else { (s!("convert"), &CONVERT) };
    let code = cache.get_or_init(|| {
        let mut blob: Option<ID3DBlob> = None;
        D3DCompile(SHADER.as_ptr().cast(), SHADER.len(), s!("wacos-hdr"), None, None, entry, s!("cs_5_0"), D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &mut blob, None)?;
        let blob = blob.ok_or(E_FAIL)?;
        Ok(std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()).to_vec())
    }).as_ref().map_err(Clone::clone)?;
    let mut shader = None;
    device.CreateComputeShader(code, None, Some(&mut shader))?;
    shader.ok_or_else(|| Error::from(E_FAIL))
}

fn texture_desc(size: (u32, u32), format: DXGI_FORMAT, bind: u32) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: size.0, Height: size.1, MipLevels: 1, ArraySize: 1, Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT, BindFlags: bind, ..Default::default()
    }
}

unsafe fn texture(device: &ID3D11Device, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D> {
    let mut value = None;
    device.CreateTexture2D(desc, None, Some(&mut value))?;
    value.ok_or_else(|| Error::from(E_FAIL))
}

unsafe fn srv(device: &ID3D11Device, texture: &ID3D11Texture2D) -> Result<ID3D11ShaderResourceView> {
    let mut value = None;
    device.CreateShaderResourceView(texture, None, Some(&mut value))?;
    value.ok_or_else(|| Error::from(E_FAIL))
}

unsafe fn uav(device: &ID3D11Device, texture: &ID3D11Texture2D) -> Result<ID3D11UnorderedAccessView> {
    let mut value = None;
    device.CreateUnorderedAccessView(texture, None, Some(&mut value))?;
    value.ok_or_else(|| Error::from(E_FAIL))
}

impl ToneMapper {
    pub(super) fn new(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<Self> {
        unsafe {
            let mut params = None;
            device.CreateBuffer(&D3D11_BUFFER_DESC {
                ByteWidth: size_of::<Parameters>() as u32,
                Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            }, None, Some(&mut params))?;
            let peak = texture(device, &texture_desc((1, 1), DXGI_FORMAT_R32_UINT, (D3D11_BIND_UNORDERED_ACCESS.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32))?;
            Ok(Self {
                device: device.clone(), context: context.clone(), measure: compile(device, true)?,
                convert: compile(device, false)?, params: params.ok_or(E_FAIL)?,
                peak_srv: srv(device, &peak)?, peak_uav: uav(device, &peak)?, input: None, output: None,
            })
        }
    }

    pub(super) fn convert(&mut self, source: &ID3D11Texture2D, crop: RECT, white: f32, size: (u32, u32), alpha: bool, bottom_up: bool, out: &mut Vec<u8>) -> Result<()> {
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            source.GetDesc(&mut desc);
            if desc.Format != DXGI_FORMAT_R16G16B16A16_FLOAT || crop.left < 0 || crop.top < 0 || crop.right > desc.Width as i32
                || crop.bottom > desc.Height as i32 || crop.right <= crop.left || crop.bottom <= crop.top || size.0 == 0 || size.1 == 0 {
                return Err(E_FAIL.into());
            }
            let input_size = ((crop.right - crop.left) as u32, (crop.bottom - crop.top) as u32);
            let (input, x, y) = if desc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32 != 0 {
                (srv(&self.device, source)?, crop.left as u32, crop.top as u32)
            } else {
                if self.input.as_ref().is_none_or(|(size, _, _)| *size != input_size) {
                    let input = texture(&self.device, &texture_desc(input_size, desc.Format, D3D11_BIND_SHADER_RESOURCE.0 as u32))?;
                    let view = srv(&self.device, &input)?;
                    self.input = Some((input_size, input, view));
                }
                let (_, input, view) = self.input.as_ref().ok_or(E_FAIL)?;
                let area = D3D11_BOX { left: crop.left as u32, top: crop.top as u32, front: 0, right: crop.right as u32, bottom: crop.bottom as u32, back: 1 };
                self.context.CopySubresourceRegion(input, 0, 0, 0, 0, source, 0, Some(&area));
                (view.clone(), 0, 0)
            };
            if self.output.as_ref().is_none_or(|output| output.size != size) {
                let desc = texture_desc(size, DXGI_FORMAT_R8G8B8A8_UNORM, D3D11_BIND_UNORDERED_ACCESS.0 as u32);
                let gpu = texture(&self.device, &desc)?;
                let view = uav(&self.device, &gpu)?;
                let cpu = texture(&self.device, &D3D11_TEXTURE2D_DESC {
                    Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, ..desc
                })?;
                self.output = Some(Output { size, texture: gpu, uav: view, staging: cpu });
            }
            let output = self.output.as_ref().ok_or(E_FAIL)?;
            let params = Parameters {
                crop: [x, y, input_size.0, input_size.1],
                dest: [size.0, size.1, u32::from(alpha), 0],
                scale: [white.max(1.0), 0.0, 0.0, 0.0],
            };
            let ctx = &self.context;
            let clear = [None];
            ctx.UpdateSubresource(&self.params, 0, None, (&params as *const Parameters).cast(), 0, 0);
            ctx.CSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            ctx.ClearUnorderedAccessViewUint(&self.peak_uav, &[0; 4]);
            ctx.CSSetShader(&self.measure, None);
            ctx.CSSetShaderResources(0, Some(&[Some(input.clone())]));
            ctx.CSSetUnorderedAccessViews(0, 1, Some([Some(self.peak_uav.clone())].as_ptr()), None);
            ctx.Dispatch(input_size.0.div_ceil(32), input_size.1.div_ceil(32), 1);
            ctx.CSSetUnorderedAccessViews(0, 1, Some(clear.as_ptr()), None);
            ctx.CSSetShader(&self.convert, None);
            ctx.CSSetShaderResources(1, Some(&[Some(self.peak_srv.clone())]));
            ctx.CSSetUnorderedAccessViews(1, 1, Some([Some(output.uav.clone())].as_ptr()), None);
            ctx.Dispatch(size.0.div_ceil(16), size.1.div_ceil(8), 1);
            ctx.CSSetUnorderedAccessViews(1, 1, Some(clear.as_ptr()), None);
            ctx.CSSetShaderResources(0, Some(&[None, None]));
            ctx.CopyResource(&output.staging, &output.texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&output.staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let (stride, height) = (size.0 as usize * 4, size.1 as usize);
            out.resize(stride * height, 0);
            for (row, target) in out.chunks_exact_mut(stride).enumerate() {
                let y = if bottom_up { height - 1 - row } else { row };
                let src = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                target.copy_from_slice(std::slice::from_raw_parts(src, stride));
            }
            ctx.Unmap(&output.staging, 0);
        }
        Ok(())
    }
}

pub(super) struct MonitorCapture {
    display: Display,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    mapper: ToneMapper,
    latest: Vec<u8>,
}

impl MonitorCapture {
    pub(super) fn new(display: Display) -> Result<Self> {
        if !capture_supported()? { return Err(E_FAIL.into()); }
        let (device, context, graphics_device) = capture_device()?;
        let mapper = ToneMapper::new(&device, &context)?;
        let interop = capture_item_interop()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(display.handle)? };
        let size = item.Size()?;
        let pool = capture_pool(&graphics_device, FP16, 2, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsCursorCaptureEnabled(false);
        let _ = session.SetIsBorderRequired(false);
        session.StartCapture()?;
        Ok(Self { display, pool, session, mapper, latest: Vec::new() })
    }

    pub(super) fn capture(&mut self, screen: RECT, size: (u32, u32), bottom_up: bool) -> Result<&[u8]> {
        let deadline = Instant::now() + Duration::from_millis(650);
        loop {
            if let Ok(frame) = self.pool.TryGetNextFrame() {
                let result = (|| {
                    let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
                    let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
                    let current = frame.ContentSize()?;
                    let relative = translate(screen, -self.display.rect.left, -self.display.rect.top);
                    if relative.right > current.Width || relative.bottom > current.Height { return Err(E_FAIL.into()); }
                    self.mapper.convert(&texture, relative, self.display.white.unwrap_or(1.0), size, false, bottom_up, &mut self.latest)
                })();
                let _ = frame.Close();
                result?;
                return Ok(&self.latest);
            }
            if !self.latest.is_empty() { return Ok(&self.latest); }
            if Instant::now() >= deadline { return Err(E_FAIL.into()); }
            std::thread::sleep(Duration::from_millis(4));
        }
    }
}

impl Drop for MonitorCapture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

pub(super) fn paste(whole: RECT, region: RECT, image: &mut [u8], piece: &[u8], bottom_up: bool) {
    let full_width = (whole.right - whole.left) as usize;
    let full_height = (whole.bottom - whole.top) as usize;
    let width = (region.right - region.left) as usize;
    let height = (region.bottom - region.top) as usize;
    let x = (region.left - whole.left) as usize;
    let top = (region.top - whole.top) as usize;
    let row = if bottom_up { full_height - top - height } else { top };
    for (i, pixels) in piece.chunks_exact(width * 4).take(height).enumerate() {
        let start = ((row + i) * full_width + x) * 4;
        image[start..start + width * 4].copy_from_slice(pixels);
    }
}

type HdrRegion = (isize, RECT, f32, RECT);

fn hdr_regions(screen: RECT) -> Vec<HdrRegion> {
    displays().into_iter().filter_map(|display| {
        let region = intersect(screen, display.rect)?;
        Some((display.handle.0 as isize, display.rect, display.white?, region))
    }).collect()
}

fn open_regions(regions: Vec<HdrRegion>) -> Vec<(RECT, MonitorCapture)> {
    regions.into_iter().filter_map(|(handle, rect, white, region)| {
        let display = Display { handle: HMONITOR(handle as *mut _), rect, white: Some(white) };
        Some((region, MonitorCapture::new(display).ok()?))
    }).collect()
}

fn region_size(r: RECT) -> (u32, u32) {
    ((r.right - r.left) as u32, (r.bottom - r.top) as u32)
}

pub(super) fn patch_snapshot(screen: RECT, image: &mut [u8]) {
    let hdr = hdr_regions(screen);
    if hdr.is_empty() { return; }
    std::thread::scope(|scope| {
        let _ = scope.spawn(move || unsafe {
            if RoInitialize(RO_INIT_MULTITHREADED).is_err() { return; }
            for (region, mut capture) in open_regions(hdr) {
                if let Ok(piece) = capture.capture(region, region_size(region), false) {
                    paste(screen, region, image, piece, false);
                }
            }
            RoUninitialize();
        }).join();
    });
}

pub(super) struct SnapshotWorker {
    screen: RECT,
    requests: mpsc::Sender<mpsc::Sender<Vec<(RECT, Vec<u8>)>>>,
}

impl SnapshotWorker {
    pub(super) fn new(screen: RECT) -> Option<Self> {
        let regions = hdr_regions(screen);
        if regions.is_empty() { return None; }
        let (requests, receive) = mpsc::channel::<mpsc::Sender<Vec<(RECT, Vec<u8>)>>>();
        std::thread::spawn(move || unsafe {
            if RoInitialize(RO_INIT_MULTITHREADED).is_err() { return; }
            let mut captures = open_regions(regions);
            while let Ok(reply) = receive.recv() {
                let mut patches = Vec::new();
                captures.retain_mut(|(region, capture)| {
                    if let Ok(piece) = capture.capture(*region, region_size(*region), false) {
                        patches.push((*region, piece.to_vec()));
                        true
                    } else {
                        false
                    }
                });
                let _ = reply.send(patches);
                if captures.is_empty() { break; }
            }
            drop(captures);
            RoUninitialize();
        });
        Some(Self { screen, requests })
    }

    pub(super) fn patch(&self, image: &mut [u8]) {
        let (reply, result) = mpsc::channel();
        if self.requests.send(reply).is_err() { return; }
        if let Ok(patches) = result.recv_timeout(Duration::from_millis(700)) {
            for (region, piece) in patches {
                paste(self.screen, region, image, &piece, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn rect(l: i32, t: i32, r: i32, b: i32) -> RECT {
        RECT { left: l, top: t, right: r, bottom: b }
    }

    #[test]
    fn mixed_display_crop_preserves_sdr_and_handles_negative_origins_in_both_row_orders() {
        let all = rect(-3, -1, 3, 2);
        let hdr = intersect(all, rect(-4, 0, 0, 3)).unwrap();
        assert_eq!(hdr, rect(-3, 0, 0, 2));
        for bottom_up in [false, true] {
            let mut canvas = [17; 6 * 3 * 4];
            let mut hdr_bytes = [0; 3 * 2 * 4];
            hdr_bytes[..12].fill(91);
            hdr_bytes[12..].fill(135);
            paste(all, hdr, &mut canvas, &hdr_bytes, bottom_up);
            let expected = if bottom_up { [91, 135, 17] } else { [17, 91, 135] };
            for (row, value) in canvas.chunks_exact(6 * 4).zip(expected) {
                assert!(row[..12].iter().all(|&b| b == value));
                assert!(row[12..].iter().all(|&b| b == 17));
            }
        }
    }

    fn linear(level: u8) -> f32 {
        let unit = level as f32 / 255.0;
        if unit <= 0.04045 { unit / 12.92 } else { ((unit + 0.055) / 1.055).powf(2.4) }
    }

    fn half(value: f32) -> u16 {
        if value == 0.0 { return 0; }
        let bits = value.to_bits();
        let e = ((bits >> 23) & 255) - 112;
        ((e << 10) | ((bits & 0x7f_ffff) >> 13)) as u16
    }

    fn pixel(rgb: [u8; 3], white: f32) -> [u16; 4] {
        [half(linear(rgb[0]) * white), half(linear(rgb[1]) * white), half(linear(rgb[2]) * white), half(1.0)]
    }

    unsafe fn fp16_texture(device: &ID3D11Device, width: u32, height: u32, data: &[[u16; 4]]) -> ID3D11Texture2D {
        let desc = texture_desc((width, height), DXGI_FORMAT_R16G16B16A16_FLOAT, D3D11_BIND_SHADER_RESOURCE.0 as u32);
        let upload = D3D11_SUBRESOURCE_DATA { pSysMem: data.as_ptr().cast(), SysMemPitch: width * 8, SysMemSlicePitch: 0 };
        let mut tex = None;
        device.CreateTexture2D(&desc, Some(&upload), Some(&mut tex)).unwrap();
        tex.unwrap()
    }

    fn approx(actual: &[u8], expected: [u8; 4], tolerance: u8) {
        assert!(actual.iter().zip(expected).all(|(&a, b)| a.abs_diff(b) <= tolerance), "{actual:?} != {expected:?}");
    }

    #[test]
    #[ignore = "requires a Direct3D 11 hardware adapter"]
    fn gpu_preserves_sdr_reference_white_rolls_highlights_and_benchmarks_4k() {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED).unwrap();
            {
                let (device, context, _) = capture_device().unwrap();
                let mut mapper = ToneMapper::new(&device, &context).unwrap();
                let white = 2.5;
                let pixels = [pixel([217, 196, 180], white), pixel([193; 3], white), pixel([254; 3], white)];
                let sdr = fp16_texture(&device, 3, 1, &pixels);
                let mut out = Vec::new();
                mapper.convert(&sdr, rect(0, 0, 3, 1), white, (3, 1), false, false, &mut out).unwrap();
                approx(&out[..4], [180, 196, 217, 255], 1);
                approx(&out[4..8], [193, 193, 193, 255], 1);
                approx(&out[8..], [254, 254, 254, 255], 1);
                let mut pixels = [pixel([193; 3], white); 16];
                for (i, factor) in [1.2, 1.8, 3.2, 5.0].into_iter().enumerate() {
                    pixels[1 + i * 4] = [half(factor * white), half(factor * white), half(factor * white), half(1.0)];
                }
                let highlights = fp16_texture(&device, 16, 1, &pixels);
                mapper.convert(&highlights, rect(0, 0, 16, 1), white, (16, 1), false, false, &mut out).unwrap();
                approx(&out[..4], [193, 193, 193, 255], 1);
                let levels = [out[4], out[20], out[36], out[52]];
                assert!(levels.windows(2).all(|levels| levels[0] < levels[1]), "{levels:?}");
                let four_k = fp16_texture(&device, 3840, 2160, &vec![pixel([193; 3], white); 3840 * 2160]);
                let frame = rect(0, 0, 3840, 2160);
                mapper.convert(&four_k, frame, white, (3840, 2160), false, true, &mut out).unwrap();
                let mut timings = Vec::new();
                for _ in 0..12 {
                    let start = Instant::now();
                    mapper.convert(&four_k, frame, white, (3840, 2160), false, true, &mut out).unwrap();
                    timings.push(start.elapsed().as_secs_f64() * 1000.0);
                }
                timings.sort_by(f64::total_cmp);
                println!("GPU 3840×2160 FP16 → SDR BGRA, median {:.2} ms, range {:.2}–{:.2} ms", timings[6], timings[0], timings[11]);
            }
            RoUninitialize();
        }
    }

    #[test]
    #[ignore = "shows only a synthetic patch window on an HDR monitor"]
    fn native_hdr_monitor_and_isolated_window_restore_sdr_patch_colors() {
        use comum::windows::core::w;
        use comum::windows::Win32::Foundation::{COLORREF, LRESULT, WPARAM};
        use comum::windows::Win32::Graphics::Dwm::DwmFlush;
        use comum::windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use comum::windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
        use comum::windows::Win32::UI::WindowsAndMessaging::*;
        unsafe extern "system" fn proc(h: HWND, event: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            if event == WM_PAINT {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                for (r, rgb) in [(rect(0, 0, 150, 140), 0x00b4c4d9), (rect(150, 0, 300, 140), 0x00c1c1c1)] {
                    let brush = CreateSolidBrush(COLORREF(rgb));
                    FillRect(dc, &r, brush);
                    let _ = DeleteObject(brush);
                }
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            } else {
                DefWindowProcW(h, event, w, l)
            }
        }
        unsafe {
            let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let Some(display) = displays().into_iter().find(|display| display.white.is_some()) else {
                println!("no HDR output available");
                return;
            };
            RoInitialize(RO_INIT_MULTITHREADED).unwrap();
            let class = w!("WacOS_HdrCaptureFixture");
            let instance = GetModuleHandleW(None).unwrap().into();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: instance, lpszClassName: class, ..Default::default() });
            let x = display.rect.left + ((display.rect.right - display.rect.left) - 300) / 2;
            let y = display.rect.top + ((display.rect.bottom - display.rect.top) - 140) / 2;
            let fixture = CreateWindowExW(WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, class, w!(""), WS_POPUP | WS_VISIBLE,
                x, y, 300, 140, None, None, instance, None).unwrap();
            let _ = UpdateWindow(fixture);
            let _ = DwmFlush();
            let region = rect(x, y, x + 300, y + 140);
            let region_samples = |data: &[u8]| {
                let first = &data[(60 * 300 + 50) * 4..][..4];
                let second = &data[(60 * 300 + 220) * 4..][..4];
                (first.to_vec(), second.to_vec())
            };
            let mut monitor = MonitorCapture::new(display).unwrap();
            let from_monitor = monitor.capture(region, (300, 140), false).unwrap();
            let sample_monitor = region_samples(from_monitor);
            drop(monitor);
            let image = crate::wgc_capture(fixture, region, None).unwrap();
            let sample_window = region_samples(&image.px);
            let mut pid = 0;
            GetWindowThreadProcessId(fixture, Some(&mut pid));
            for (fps, target) in [
                (30, crate::recording::Source::Screen(region)),
                (60, crate::recording::Source::Window { handle: fixture.0 as isize, process: pid, bounds: region }),
            ] {
                let path = std::env::temp_dir().join(format!("wacos-hdr-fixture-{}-{fps}.mp4", std::process::id()));
                fs::OpenOptions::new().create_new(true).write(true).open(&path).unwrap();
                let mut recording = crate::recording::Recording::start_with_options(
                    target, path.clone(), crate::recording::Options { fps, ..Default::default() },
                ).unwrap();
                let timeout = Instant::now() + Duration::from_secs(8);
                let (_, _, poster) = loop {
                    if let Some(poster) = recording.poster() { break poster; }
                    if let Some(result) = recording.result() { panic!("recording stopped before poster: {result:?}"); }
                    assert!(Instant::now() < timeout, "timed out waiting for {fps} fps HDR recording");
                    std::thread::sleep(Duration::from_millis(10));
                };
                let recorded = region_samples(&poster);
                std::thread::sleep(Duration::from_millis(180));
                recording.stop();
                loop {
                    if let Some(result) = recording.result() { result.unwrap(); break; }
                    assert!(Instant::now() < timeout, "timed out stopping {fps} fps HDR recording");
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(fs::metadata(&path).unwrap().len() > 0);
                fs::remove_file(path).unwrap();
                println!("HDR {fps} fps recording poster: {recorded:?}");
                approx(&recorded.0, [180, 196, 217, 255], 3);
                approx(&recorded.1, [193, 193, 193, 255], 3);
            }
            DestroyWindow(fixture).unwrap();
            RoUninitialize();
            println!("HDR SDR-white ratio {:?}, monitor {:?}, isolated window {:?}", display.white, sample_monitor, sample_window);
            approx(&sample_monitor.0, [180, 196, 217, 255], 3);
            approx(&sample_monitor.1, [193, 193, 193, 255], 3);
            approx(&sample_window.0, [180, 196, 217, 255], 3);
            approx(&sample_window.1, [193, 193, 193, 255], 3);
        }
    }
}
