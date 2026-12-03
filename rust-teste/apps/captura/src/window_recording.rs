use crate::{capture_device, capture_item_interop, capture_pool, capture_supported, localized};
use crate::hdr_capture::{self, ToneMapper};
use comum::windows::core::{Error, Interface, Result};
use comum::windows::Graphics::Capture::*;
use comum::windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use comum::windows::Graphics::DirectX::DirectXPixelFormat;
use comum::windows::Graphics::SizeInt32;
use comum::windows::Win32::Foundation::{E_FAIL, HWND, RECT};
use comum::windows::Win32::Graphics::Direct3D11::*;
use comum::windows::Win32::Graphics::Gdi::HMONITOR;
use comum::windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use comum::windows::Win32::UI::WindowsAndMessaging::{
    GetWindowThreadProcessId, IsIconic, IsWindowVisible,
};
use std::time::{Duration, Instant};

pub(super) struct WindowCapture {
    handle: HWND,
    pid: u32,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    graphics_device: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    format: DirectXPixelFormat,
    staging: Option<(u32, u32, ID3D11Texture2D)>,
    hdr: Option<ToneMapper>,
    converted: Vec<u8>,
    monitor: HMONITOR,
    white: f32,
    output: Vec<u8>,
    width: usize,
    height: usize,
    first_frame: bool,
}

impl WindowCapture {
    pub(super) fn new(
        handle: isize,
        pid: u32,
        width: i32,
        height: i32,
    ) -> std::result::Result<Self, String> {
        let handle = HWND(handle as *mut _);
        if !window_available(handle, pid) {
            return Err(localized(
                "A janela selecionada não está mais disponível.",
                "The selected window is no longer available.",
                "La fenêtre sélectionnée n’est plus disponible.",
            ));
        }
        Self::open(handle, pid, width as usize, height as usize).map_err(|error| {
            format!(
                "{} {error}",
                localized(
                    "Não foi possível iniciar a captura isolada da janela.",
                    "Couldn’t start recording the selected window.",
                    "Impossible de démarrer l’enregistrement de cette fenêtre."
                )
            )
        })
    }

    fn open(handle: HWND, pid: u32, width: usize, height: usize) -> Result<Self> {
        if !capture_supported()? {
            return Err(E_FAIL.into());
        }
        let (device, context, graphics_device) = capture_device()?;
        let interop = capture_item_interop()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(handle)? };
        let size = item.Size()?;
        let displays = hdr_capture::displays();
        let monitor = hdr_capture::window_monitor(handle);
        let white = displays.iter().find(|display| display.handle == monitor).and_then(|display| display.white).unwrap_or(1.0);
        let fp16 = displays.iter().any(|display| display.white.is_some());
        let hdr = fp16.then(|| ToneMapper::new(&device, &context).ok()).flatten();
        let format = if hdr.is_some() { hdr_capture::FP16 } else { hdr_capture::BGRA8 };
        let pool = capture_pool(&graphics_device, format, 2, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsCursorCaptureEnabled(false);
        let capture = Self {
            handle,
            pid,
            device,
            context,
            graphics_device,
            pool,
            session,
            size,
            format,
            staging: None,
            hdr,
            converted: Vec::new(),
            monitor,
            white,
            output: vec![0; width * height * 4],
            width,
            height,
            first_frame: true,
        };
        capture.session.StartCapture()?;
        Ok(capture)
    }

    pub(super) fn capture(&mut self) -> std::result::Result<Option<&[u8]>, String> {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if !window_available(self.handle, self.pid) {
                return Ok(None);
            }
            if let Ok(frame) = self.pool.TryGetNextFrame() {
                let result = self.copy(&frame);
                let _ = frame.Close();
                let recorded =
                    result.map_err(|error| format!("Windows.Graphics.Capture: {error}"))?;
                self.first_frame &= !recorded;
            }
            if !self.first_frame {
                return Ok(Some(&self.output));
            }
            if Instant::now() >= deadline {
                return Err(localized(
                    "Nenhum quadro recebido da janela selecionada.",
                    "No video frame received from the selected window.",
                    "Aucune image reçue de la fenêtre sélectionnée.",
                ));
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    }

    fn copy(&mut self, frame: &Direct3D11CaptureFrame) -> Result<bool> {
        let size = frame.ContentSize()?;
        if size.Width <= 0 || size.Height <= 0 {
            return Ok(false);
        }
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        let tex: ID3D11Texture2D = unsafe { access.GetInterface()? };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut desc) };
        if size != self.size {
            frame.Close()?;
            self.pool.Recreate(&self.graphics_device, self.format, 2, size)?;
            self.size = size;
            return Ok(false);
        }
        let (width, height) = (
            desc.Width.min(size.Width as u32) as usize,
            desc.Height.min(size.Height as u32) as usize,
        );
        if let Some(hdr) = &mut self.hdr {
            let monitor = hdr_capture::window_monitor(self.handle);
            if monitor != self.monitor {
                self.monitor = monitor;
                self.white = hdr_capture::displays().into_iter()
                    .find(|display| display.handle == monitor).and_then(|display| display.white).unwrap_or(1.0);
            }
            let crop = RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 };
            if (width, height) == (self.width, self.height) {
                hdr.convert(&tex, crop, self.white, (width as u32, height as u32), true, true, &mut self.output)?;
            } else {
                hdr.convert(&tex, crop, self.white, (width as u32, height as u32), true, false, &mut self.converted)?;
                fit_bottom_up(&self.converted, width * 4, (width, height), &mut self.output, (self.width, self.height));
            }
            return Ok(true);
        }
        if self
            .staging
            .as_ref()
            .is_none_or(|(w, h, _)| (*w, *h) != (desc.Width, desc.Height))
        {
            let staging_desc = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
                ..desc
            };
            let mut staging = None;
            unsafe {
                self.device
                    .CreateTexture2D(&staging_desc, None, Some(&mut staging))?
            };
            self.staging = Some((
                desc.Width,
                desc.Height,
                staging.ok_or_else(|| Error::from(E_FAIL))?,
            ));
        }
        let (_, _, staging) = self.staging.as_ref().unwrap();
        unsafe {
            self.context.CopyResource(staging, &tex);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let stride = mapped.RowPitch as usize;
            let pixels = std::slice::from_raw_parts(mapped.pData.cast(), stride * height);
            fit_bottom_up(
                pixels,
                stride,
                (width, height),
                &mut self.output,
                (self.width, self.height),
            );
            self.context.Unmap(staging, 0);
        }
        Ok(true)
    }
}

impl Drop for WindowCapture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

fn window_available(handle: HWND, expected_pid: u32) -> bool {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(handle, Some(&mut pid));
        pid != 0
            && pid == expected_pid
            && IsWindowVisible(handle).as_bool()
            && !IsIconic(handle).as_bool()
    }
}

/// Windows.Graphics.Capture is top-down. The encoder expects a bottom-up RGB32 DIB.
fn fit_bottom_up(
    source: &[u8],
    stride: usize,
    (sw, sh): (usize, usize),
    output: &mut [u8],
    (width, height): (usize, usize),
) {
    let scale = (width as f64 / sw as f64).min(height as f64 / sh as f64);
    let (w, h) = (
        ((sw as f64 * scale).round() as usize).clamp(1, width),
        ((sh as f64 * scale).round() as usize).clamp(1, height),
    );
    let (left, top) = ((width - w) / 2, (height - h) / 2);
    if w != width || h != height {
        output.fill(0);
    }
    for y in 0..h {
        let source_y = y * sh / h * stride;
        let row_start = ((height - 1 - top - y) * width + left) * 4;
        let row = &mut output[row_start..row_start + w * 4];
        if w == sw {
            row.copy_from_slice(&source[source_y..source_y + w * 4]);
        } else {
            for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                let i = source_y + x * sw / w * 4;
                pixel.copy_from_slice(&source[i..i + 4]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_frame_ignores_row_padding_and_letterboxes_without_flipping_the_video() {
        let source = [
            0, 0, 200, 255, 99, 99, 99, 99, 200, 0, 0, 255, 99, 99, 99, 99,
        ];
        let mut output = [0; 4 * 2 * 4];
        fit_bottom_up(&source, 8, (1, 2), &mut output, (4, 2));
        assert_eq!(&output[4..8], [200, 0, 0, 255]);
        assert_eq!(&output[20..24], [0, 0, 200, 255]);
        assert_eq!(&output[8..16], [0; 8]);
    }

    #[test]
    #[ignore = "requires an interactive compositor; creates two synthetic solid-color windows"]
    fn graphics_capture_excludes_a_synthetic_window_covering_the_target() {
        use comum::windows::core::w;
        use comum::windows::Win32::Foundation::{COLORREF, HINSTANCE, LPARAM, LRESULT, WPARAM};
        use comum::windows::Win32::Graphics::Dwm::DwmFlush;
        use comum::windows::Win32::Graphics::Gdi::{CreateSolidBrush, UpdateWindow};
        use comum::windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use comum::windows::Win32::System::Threading::GetCurrentProcessId;
        use comum::windows::Win32::UI::WindowsAndMessaging::*;
        unsafe extern "system" fn fixture_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            DefWindowProcW(h, m, w, l)
        }
        let _mf = crate::recording::MediaFoundation::start().unwrap();
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None).unwrap().into();
            let target_class = w!("WacOSRedWindowFixture");
            let cover_class = w!("WacOSBlueWindowFixture");
            let target_brush = CreateSolidBrush(COLORREF(0x0000dc));
            let cover_brush = CreateSolidBrush(COLORREF(0xdc0000));
            for (name, brush) in [(target_class, target_brush), (cover_class, cover_brush)] {
                let class = WNDCLASSW {
                    hInstance: instance,
                    lpszClassName: name,
                    lpfnWndProc: Some(fixture_proc),
                    hbrBackground: brush,
                    ..Default::default()
                };
                assert_ne!(RegisterClassW(&class), 0);
            }
            let target = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                target_class,
                w!(""),
                WS_POPUP | WS_VISIBLE,
                24,
                24,
                128,
                96,
                None,
                None,
                instance,
                None,
            )
            .unwrap();
            let _ = UpdateWindow(target);
            let cover = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                cover_class,
                w!(""),
                WS_POPUP | WS_VISIBLE,
                24,
                24,
                128,
                96,
                None,
                None,
                instance,
                None,
            )
            .unwrap();
            let _ = UpdateWindow(cover);
            let _ = DwmFlush();
            let checked = (|| {
                let mut recording =
                    WindowCapture::new(target.0 as isize, GetCurrentProcessId(), 128, 96)?;
                let frame = recording.capture()?.ok_or("Target disappeared")?;
                let middle = (48 * 128 + 64) * 4;
                Ok::<[u8; 3], String>(frame[middle..middle + 3].try_into().unwrap())
            })();
            let _ = DestroyWindow(cover);
            let _ = DestroyWindow(target);
            let _ = UnregisterClassW(cover_class, instance);
            let _ = UnregisterClassW(target_class, instance);
            let [b, g, r] = checked.unwrap();
            assert!(
                r > 180 && g < 30 && b < 30,
                "expected target red instead of occluding blue: {r} {g} {b}"
            );
        }
    }
}
