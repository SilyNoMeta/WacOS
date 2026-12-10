//! Captura de Tela (src\captura\main.cpp): Cmd+Shift+3/4/5 do macOS. Fica residente ("SequoiaCapturaMsg" recebe a
//! mensagem registrada "SequoiaCaptura": wParam 3 tela inteira, 4 região/janela, 5 barra; lParam 1 = só para a área de
//! transferência). A tela é congelada no atalho; janelas por monitor mostram a foto com a mira, o escurecimento e a barra.
//! A janela sozinha vem pela Windows.Graphics.Capture, com cantos e a sombra do Mac em PNG transparente.
//! Linha de comando: /3 /4 /5 [/c], /residente, /sair (como o C++).
//! Teste sem tocar na tela de verdade: --foto saida.png desenha a barra do Win+Shift+5 sobre uma tela sintética;
//! --foto-sombra saida.png grava uma janela sintética com os cantos e a sombra.
#![windows_subsystem = "windows"]

mod history;
mod capture_preferences;
mod hotkey_ui;
mod capture_chrome;
mod clipboard;
#[cfg(test)]
mod capture_visual_test;
mod hotkeys;
mod hdr_capture;
mod pinned_image;
mod pointer_trace;
mod recording;
mod shortcut_caption;
mod scroll_capture;
mod video_export;
mod video_studio;
mod video_timeline;

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use comum::app2d::{self, d2d, dw, salvar_png};
use comum::capture_destination::{self, CaptureKind, ImageFormat};
use recording::{Options as RecordingOptions, RecordingAudio, RecordingQuality, Source};
use comum::windows::core::*;
use comum::windows::Graphics::Capture::*;
use comum::windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use comum::windows::Graphics::DirectX::DirectXPixelFormat;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Direct2D::Common::*;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use comum::windows::Win32::Graphics::Direct3D11::*;
use comum::windows::Win32::Graphics::DirectWrite::*;
use comum::windows::Win32::Graphics::Dwm::*;
use comum::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use comum::windows::Win32::Graphics::Dxgi::IDXGIDevice;
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::Graphics::Imaging::*;
use comum::windows::Win32::Media::Audio::*;
use comum::windows::Win32::System::Com::StructuredStorage::*;
use comum::windows::Win32::System::Com::*;
use comum::windows::Win32::System::DataExchange::*;
use comum::windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use comum::windows::Win32::System::LibraryLoader::{GetModuleHandleExW, GetModuleHandleW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN};
use comum::windows::Win32::System::Memory::*;
use comum::windows::Win32::System::Ole::*;
use comum::windows::Win32::System::Performance::*;
use comum::windows::Win32::System::Threading::*;
use comum::windows::Win32::System::WinRT::Direct3D11::*;
use comum::windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use comum::windows::Win32::System::WinRT::{RoGetActivationFactory, RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use comum::windows::Win32::UI::HiDpi::*;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::Shell::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::*;

const WM_APP_KEY: u32 = WM_APP + 1;
const WM_APP_THUMB_COPIED: u32 = WM_APP + 2;
const T_COUNT: usize = 7;
const T_RECORDING: usize = 8;
const CAPTURE_WINDOW: i32 = 6;
const RECORD_SCREEN: i32 = 7;
const RECORD_REGION: i32 = 8;
const STOP_RECORDING: i32 = 9;
const SHOW_HISTORY: i32 = 10;
const RECORD_WINDOW: i32 = 11;
const SCROLL_VERTICAL: i32 = 20;
const SCROLL_HORIZONTAL: i32 = 21;
const EXTRACT_TEXT: i32 = 22;
const SCAN_QR: i32 = 23;
const SHOW_SHORTCUTS: i32 = 12;
const UNLOCK_PINS: i32 = 35;
const CLOSE_PINS: i32 = 36;
const RESTORE_THUMBNAIL: i32 = 37;
const SHOW_HISTORY_STRIP: i32 = 38;
const PAUSE_RECORDING: i32 = 13;
const RESUME_RECORDING: i32 = 14;
const FLAG_CLIPBOARD: isize = 1;
const FLAG_FILE: isize = 2;
const FLAG_MONITOR: isize = 4;
const FLAG_DIRECT: isize = 8;

fn localized(pt: &str, en: &str, fr: &str) -> String {
    if idioma::current() == idioma::FR { fr.to_string() } else { tr_pick(pt, en) }
}

// ---------------------------------------------------------------- opções (Shell\captura.txt)
#[derive(Clone)]
struct Cfg {
    dest: i32, // 0 Mesa, 1 Documentos, 2 Área de Transferência, 3 Imagens › Capturas de Tela, 4 Outro Local
    other: String,
    timer: i32,
    mode: i32,
    thumb: bool,
    remember: bool,
    pointer: bool,
    copiar: bool,
    has_sel: bool,
    sel: RECT,
    recording: RecordingOptions,
    preferences: capture_preferences::Preferences,
    image_format: ImageFormat,
    jpeg_quality: u8,
    window_shadow: bool,
    window_background: u8,
    window_padding: u16,
}
impl Default for Cfg {
    fn default() -> Self {
        Cfg { dest: 3, other: String::new(), timer: 0, mode: 2, thumb: true, remember: true, pointer: false, copiar: true, has_sel: false, sel: RECT::default(), recording: RecordingOptions::default(), preferences: capture_preferences::Preferences::default(), image_format: ImageFormat::Png, jpeg_quality: capture_destination::DEFAULT_JPEG_QUALITY, window_shadow: true, window_background: 0, window_padding: 0 }
    }
}
fn load_cfg() -> Cfg {
    let mut c = Cfg::default();
    for l in app2d::read_lines(&data_path("captura.txt")) {
        let l = l.trim_end();
        if l.starts_with('#') {
            continue;
        }
        let Some((k, v)) = l.split_once('=') else { continue };
        let n: i32 = v.trim().parse().unwrap_or(0);
        match k {
            "destino" => c.dest = n.clamp(0, 4),
            "outro" => c.other = v.to_string(),
            "temporizador" => c.timer = if n == 5 || n == 10 { n } else { 0 },
            "modo" => c.mode = n.clamp(0, 2),
            "miniatura" => c.thumb = n != 0,
            "lembrar" => c.remember = n != 0,
            "ponteiro" => c.pointer = n != 0,
            "copiar" => c.copiar = n != 0,
            capture_destination::IMAGE_FORMAT_SETTING => c.image_format = ImageFormat::from_setting(v.trim()),
            capture_destination::JPEG_QUALITY_SETTING => c.jpeg_quality = capture_destination::parse_jpeg_quality(v),
            "janela_sombra" => c.window_shadow = n != 0,
            "janela_fundo" => c.window_background = n.clamp(0, 2) as u8,
            "janela_margem" => c.window_padding = n.clamp(0, 256) as u16,
            "video_audio" => c.recording.audio = match n { 1 => RecordingAudio::Microphone, 2 => RecordingAudio::System, 3 => RecordingAudio::MicrophoneAndSystem, _ => RecordingAudio::Off },
            "video_qualidade" => c.recording.quality = if n == 1 { RecordingQuality::Original } else { RecordingQuality::Efficient },
            "video_cursor" => c.recording.pointer = n == 1,
            "video_camera" => c.recording.camera = n == 1,
            "video_camera_id" => c.recording.camera_id = v.trim().parse().unwrap_or(0),
            "video_apresentacao" => c.recording.presentation = n == 1,
            "video_teclas" => c.recording.keys = n == 1,
            "video_fps" => c.recording.fps = if n == 15 || n == 60 { n as u32 } else { 30 },
            "video_gif" => c.recording.gif = n == 1,
            "selecao" => {
                let p: Vec<i32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                if p.len() == 4 && p[2] - p[0] >= 4 && p[3] - p[1] >= 4 {
                    c.sel = RECT { left: p[0], top: p[1], right: p[2], bottom: p[3] };
                    c.has_sel = true;
                }
            }
            _ => c.preferences.read(k, v),
        }
    }
    c
}
fn save_cfg(update_destination: bool) {
    if a().foto {
        return;
    }
    let c = &a().cfg;
    let b = |x: bool| x as i32;
    if let Err(error) = capture_destination::update_capture_settings(|settings| {
        settings.insert("video_camera_id".into(), c.recording.camera_id.to_string());
        c.preferences.save(settings);
        settings.insert(capture_destination::IMAGE_FORMAT_SETTING.into(), c.image_format.extension().into());
        settings.insert(capture_destination::JPEG_QUALITY_SETTING.into(), c.jpeg_quality.to_string());
        for (key, value) in [
            ("temporizador", c.timer), ("modo", c.mode), ("miniatura", b(c.thumb)),
            ("lembrar", b(c.remember)), ("ponteiro", b(c.pointer)), ("copiar", b(c.copiar)),
            ("janela_sombra", b(c.window_shadow)), ("janela_fundo", c.window_background as i32), ("janela_margem", c.window_padding as i32),
            ("video_audio", match c.recording.audio { RecordingAudio::Off => 0, RecordingAudio::Microphone => 1, RecordingAudio::System => 2, RecordingAudio::MicrophoneAndSystem => 3 }),
            ("video_qualidade", b(c.recording.quality == RecordingQuality::Original)), ("video_cursor", b(c.recording.pointer)), ("video_camera", b(c.recording.camera)),
            ("video_apresentacao", b(c.recording.presentation)), ("video_teclas", b(c.recording.keys)),
            ("video_fps", c.recording.fps as i32), ("video_gif", b(c.recording.gif)),
        ] {
            settings.insert(key.into(), value.to_string());
        }
        if c.has_sel {
            settings.insert("selecao".into(), format!("{},{},{},{}", c.sel.left, c.sel.top, c.sel.right, c.sel.bottom));
        }
        if update_destination {
            settings.insert("destino".into(), c.dest.to_string());
            settings.insert("outro".into(), c.other.clone());
        }
    }) {
        capture_error(&localized("Não foi possível salvar as opções.", "Couldn’t save capture options.", "Impossible d’enregistrer les options de capture."), &error.to_string());
    }
}

// ---------------------------------------------------------------- monitores
#[allow(dead_code)] // h: o C++ guarda para a captura por monitor
#[derive(Clone, Copy, Default)]
struct Mon {
    h: HMONITOR,
    rc: RECT,
    work: RECT,
    sc: f32,
    primary: bool,
}
fn monitors() -> Vec<Mon> {
    unsafe extern "system" fn cb(hm: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(hm, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(hm, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        (*(lp.0 as *mut Vec<Mon>)).push(Mon { h: hm, rc: mi.rcMonitor, work: mi.rcWork, sc: dx as f32 / 96.0, primary: mi.dwFlags & MONITORINFOF_PRIMARY != 0 });
        TRUE
    }
    let mut v: Vec<Mon> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}
fn in_rc(r: &RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}
fn mon_index_at(ms: &[Mon], p: POINT) -> Option<usize> {
    ms.iter().position(|m| in_rc(&m.rc, p)).or_else(|| ms.iter().position(|m| m.primary)).or(if ms.is_empty() { None } else { Some(0) })
}
fn center(r: &RECT) -> POINT {
    POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 }
}
fn offset(r: RECT, dx: i32, dy: i32) -> RECT {
    RECT { left: r.left + dx, top: r.top + dy, right: r.right + dx, bottom: r.bottom + dy }
}
fn norm(p: POINT, q: POINT) -> RECT {
    RECT { left: p.x.min(q.x), top: p.y.min(q.y), right: p.x.max(q.x), bottom: p.y.max(q.y) }
}

// ---------------------------------------------------------------- imagens (BGRA, alfa direto)
#[derive(Clone, Default)]
struct Img {
    w: i32,
    h: i32,
    px: Vec<u8>,
    alpha: bool,
}
#[derive(Default)]
struct Shot {
    vr: RECT,
    img: Img,
    cur: HCURSOR,
    cur_pt: POINT,
    source_pid: u32,
}
fn snap(s: &mut Shot) -> bool {
    unsafe {
        s.source_pid = window_pid(GetForegroundWindow());
        s.vr = RECT { left: GetSystemMetrics(SM_XVIRTUALSCREEN), top: GetSystemMetrics(SM_YVIRTUALSCREEN), right: 0, bottom: 0 };
        s.vr.right = s.vr.left + GetSystemMetrics(SM_CXVIRTUALSCREEN);
        s.vr.bottom = s.vr.top + GetSystemMetrics(SM_CYVIRTUALSCREEN);
        let (w_, h) = (s.vr.right - s.vr.left, s.vr.bottom - s.vr.top);
        // vidro real do Shell: Dock, barra de menus e painéis ficam fora das capturas; na hora da foto, o Shell os mostra
        let vis = reg_msg("ShellCapturaVisivel");
        let vidro = find_window("ShellMensagens");
        if let Some(v) = vidro {
            let _ = SendMessageTimeoutW(v, vis, WPARAM(1), LPARAM(0), SMTO_ABORTIFHUNG, 300, None);
        }
        let _ = DwmFlush();
        let sdc = GetDC(None);
        let mdc = CreateCompatibleDC(sdc);
        let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w_, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let mut ok = false;
        if let Ok(bm) = CreateDIBSection(sdc, &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let old = SelectObject(mdc, bm);
            ok = BitBlt(mdc, 0, 0, w_, h, sdc, s.vr.left, s.vr.top, SRCCOPY | CAPTUREBLT).is_ok();
            let _ = GdiFlush();
            if ok {
                let mut px = std::slice::from_raw_parts(bits as *const u8, (w_ * h * 4) as usize).to_vec();
                for i in (3..px.len()).step_by(4) {
                    px[i] = 255;
                }
                s.img = Img { w: w_, h, px, alpha: false };
                hdr_capture::patch_snapshot(s.vr, &mut s.img.px);
            }
            SelectObject(mdc, old);
            let _ = DeleteObject(bm);
        }
        let _ = DeleteDC(mdc);
        ReleaseDC(None, sdc);
        if let Some(v) = vidro {
            let _ = SendMessageTimeoutW(v, vis, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 300, None);
        }
        let mut ci = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
        s.cur = if GetCursorInfo(&mut ci).is_ok() && ci.flags == CURSOR_SHOWING { ci.hCursor } else { HCURSOR::default() };
        let _ = GetCursorPos(&mut s.cur_pt);
        ok
    }
}
fn crop(s: &Img, r: RECT) -> Img {
    let l = r.left.clamp(0, s.w);
    let rr_ = r.right.clamp(0, s.w);
    let t = r.top.clamp(0, s.h);
    let b = r.bottom.clamp(0, s.h);
    let (w_, h) = (rr_ - l, b - t);
    if w_ <= 0 || h <= 0 {
        return Img { alpha: s.alpha, ..Default::default() };
    }
    let mut px = vec![0u8; (w_ * h * 4) as usize];
    for y in 0..h as usize {
        let src = ((t as usize + y) * s.w as usize + l as usize) * 4;
        px[y * w_ as usize * 4..(y + 1) * w_ as usize * 4].copy_from_slice(&s.px[src..src + w_ as usize * 4]);
    }
    Img { w: w_, h, px, alpha: s.alpha }
}
/// o ponteiro do mouse (opção "Mostrar Ponteiro do Mouse") por cima de uma imagem opaca
fn draw_pointer(im: &mut Img, origin: POINT, c: HCURSOR, p: POINT) {
    if c.is_invalid() || im.w <= 0 || im.alpha {
        return;
    }
    unsafe {
        let mut ii = ICONINFO::default();
        if GetIconInfo(HICON(c.0), &mut ii).is_err() {
            return;
        }
        let (x, y) = (p.x - ii.xHotspot as i32 - origin.x, p.y - ii.yHotspot as i32 - origin.y);
        let _ = DeleteObject(ii.hbmMask);
        let _ = DeleteObject(ii.hbmColor);
        if x > im.w || y > im.h || x < -256 || y < -256 {
            return;
        }
        let sdc = GetDC(None);
        let mdc = CreateCompatibleDC(sdc);
        let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: im.w, biHeight: -im.h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut bits: *mut c_void = std::ptr::null_mut();
        if let Ok(bm) = CreateDIBSection(sdc, &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
            std::ptr::copy_nonoverlapping(im.px.as_ptr(), bits as *mut u8, im.px.len());
            let old = SelectObject(mdc, bm);
            let _ = DrawIconEx(mdc, x, y, HICON(c.0), 0, 0, 0, None, DI_NORMAL);
            let _ = GdiFlush();
            std::ptr::copy_nonoverlapping(bits as *const u8, im.px.as_mut_ptr(), im.px.len());
            for i in (3..im.px.len()).step_by(4) {
                im.px[i] = 255;
            }
            SelectObject(mdc, old);
            let _ = DeleteObject(bm);
        }
        let _ = DeleteDC(mdc);
        ReleaseDC(None, sdc);
    }
}
fn wic() -> &'static IWICImagingFactory {
    &a().wic
}
fn matte_white(channel: u8, alpha: u8) -> u8 {
    let alpha = u32::from(alpha);
    ((u32::from(channel) * alpha + 255 * (255 - alpha) + 127) / 255) as u8
}

fn encode_capture(factory: &IWICImagingFactory, im: &Img, dpi: f32, st: &IStream, jpeg_quality: Option<u8>) -> Result<()> {
    (|| -> Result<()> {
        unsafe {
            let container = if jpeg_quality.is_some() { &GUID_ContainerFormatJpeg } else { &GUID_ContainerFormatPng };
            let enc = factory.CreateEncoder(container, std::ptr::null())?;
            enc.Initialize(st, WICBitmapEncoderNoCache)?;
            let mut fr: Option<IWICBitmapFrameEncode> = None;
            let mut bag: Option<IPropertyBag2> = None;
            enc.CreateNewFrame(&mut fr, &mut bag)?;
            let fr = fr.ok_or_else(|| Error::from(E_FAIL))?;
            if let Some(quality) = jpeg_quality {
                app2d::wic_jpeg_quality(bag.as_ref().ok_or_else(|| Error::from(E_FAIL))?, quality)?;
            }
            fr.Initialize(bag.as_ref())?;
            fr.SetSize(im.w as u32, im.h as u32)?;
            fr.SetResolution(dpi as f64, dpi as f64)?; // como o Mac grava 144 ppp nas telas Retina
            let mut fmt = if im.alpha && jpeg_quality.is_none() { GUID_WICPixelFormat32bppBGRA } else { GUID_WICPixelFormat24bppBGR };
            fr.SetPixelFormat(&mut fmt)?;
            if fmt == GUID_WICPixelFormat32bppBGRA {
                let mut b = im.px.clone();
                if !im.alpha {
                    for i in (3..b.len()).step_by(4) {
                        b[i] = 255;
                    }
                }
                fr.WritePixels(im.h as u32, im.w as u32 * 4, &b)?;
            } else {
                let stride = (im.w as usize * 3 + 3) & !3;
                let mut b = vec![0u8; stride * im.h as usize];
                for y in 0..im.h as usize {
                    for x in 0..im.w as usize {
                        let s = (y * im.w as usize + x) * 4;
                        let d = y * stride + x * 3;
                        if im.alpha {
                            for channel in 0..3 {
                                b[d + channel] = matte_white(im.px[s + channel], im.px[s + 3]);
                            }
                        } else {
                            b[d..d + 3].copy_from_slice(&im.px[s..s + 3]);
                        }
                    }
                }
                fr.WritePixels(im.h as u32, stride as u32, &b)?;
            }
            fr.Commit()?;
            enc.Commit()
        }
    })()
}
fn save_png(im: &Img, dpi: f32, path: &str) -> bool {
    save_image(im, dpi, path, None)
}

fn save_image(im: &Img, dpi: f32, path: &str, quality: Option<u8>) -> bool {
    let ok = (|| unsafe {
        let s = wic().CreateStream().ok()?;
        let p = wz(path);
        s.InitializeFromFilename(pc(&p), GENERIC_WRITE.0).ok()?;
        encode_capture(wic(), im, dpi, &s.cast().ok()?, quality).ok()
    })()
    .is_some();
    if !ok {
        let _ = std::fs::remove_file(path);
    }
    ok
}
fn to_clipboard(im: &Img, dpi: f32) -> bool {
    clipboard::copy_image(wic(), im, dpi, a().msg)
}

// ---------------------------------------------------------------- janelas
#[derive(Clone, Copy)]
struct WinItem {
    h: HWND,
    pid: u32,
    r: RECT,
}
fn efb_of(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut c_void, std::mem::size_of::<RECT>() as u32).is_err() {
            let _ = GetWindowRect(h, &mut r);
        }
    }
    r
}
fn list_windows() -> Vec<WinItem> {
    let mut v = Vec::new();
    unsafe {
        let me = GetCurrentProcessId();
        let mut h = GetTopWindow(None).unwrap_or_default();
        while !h.0.is_null() {
            let next = GetWindow(h, GW_HWNDNEXT).unwrap_or_default();
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            let mut cloaked = BOOL(0);
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut c_void, 4);
            let mut skip = !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() || pid == me || ex & WS_EX_TRANSPARENT.0 != 0 || cloaked.as_bool();
            if !skip && ex & WS_EX_LAYERED.0 != 0 {
                let (mut key, mut al, mut fl) = (COLORREF(0), 255u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
                if GetLayeredWindowAttributes(h, Some(&mut key), Some(&mut al), Some(&mut fl)).is_ok() && fl.0 & LWA_ALPHA.0 != 0 && al == 0 {
                    skip = true;
                }
            }
            if !skip {
                let r = efb_of(h);
                let mut cls = [0u16; 64];
                let n = GetClassNameW(h, &mut cls);
                let c = from_w(&cls[..n as usize]);
                if r.right - r.left >= 8 && r.bottom - r.top >= 8 && !matches!(c.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd") {
                    v.push(WinItem { h, pid, r });
                }
            }
            h = next;
        }
    }
    v
}
/// Windows.Graphics.Capture de uma janela só (ou de um monitor): a imagem inteira mesmo coberta.
/// Numa thread MTA com o próprio dispositivo Direct3D (como o C++, que não pode travar a thread da janela).
fn capture_device() -> Result<(ID3D11Device, ID3D11DeviceContext, IDirect3DDevice)> {
    unsafe {
        let (mut dev, mut ctx) = (None, None);
        D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx))?;
        let dev: ID3D11Device = dev.ok_or_else(|| Error::from(E_FAIL))?;
        let ctx: ID3D11DeviceContext = ctx.ok_or_else(|| Error::from(E_FAIL))?;
        let dx: IDXGIDevice = dev.cast()?;
        let wdev = CreateDirect3D11DeviceFromDXGIDevice(&dx)?.cast()?;
        Ok((dev, ctx, wdev))
    }
}

// Workers start and tear down separate COM apartments. Request factories in the current
// apartment rather than retaining the generated WinRT statics across worker lifetimes.
fn capture_supported() -> Result<bool> {
    unsafe {
        let factory: IGraphicsCaptureSessionStatics = RoGetActivationFactory(&HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureSession"))?;
        let mut supported = false;
        (factory.vtable().IsSupported)(factory.as_raw(), &mut supported).ok()?;
        Ok(supported)
    }
}

fn pin_capture_module(method: *const c_void) -> Result<()> {
    let mut module = HMODULE::default();
    // Graphics Capture's asynchronous workers can run briefly after Close and apartment
    // teardown. Keep the implementation that owns those workers loaded until process exit.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            PCWSTR(method.cast()),
            &mut module,
        )
    }
}

fn capture_item_interop() -> Result<IGraphicsCaptureItemInterop> {
    let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    pin_capture_module(interop.vtable().CreateForWindow as *const c_void)?;
    Ok(interop)
}

fn capture_pool(device: &IDirect3DDevice, format: DirectXPixelFormat, buffers: i32, size: comum::windows::Graphics::SizeInt32) -> Result<Direct3D11CaptureFramePool> {
    unsafe {
        let factory: IDirect3D11CaptureFramePoolStatics2 = RoGetActivationFactory(&HSTRING::from("Windows.Graphics.Capture.Direct3D11CaptureFramePool"))?;
        pin_capture_module(factory.vtable().CreateFreeThreaded as *const c_void)?;
        let mut pool = std::ptr::null_mut();
        (factory.vtable().CreateFreeThreaded)(factory.as_raw(), device.as_raw(), format, buffers, size, &mut pool).ok()?;
        Type::from_abi(pool)
    }
}

fn wgc_capture(h: HWND, efb: RECT, mon: Option<HMONITOR>) -> Option<Img> {
    let (hh, mm) = (h.0 as isize, mon.map(|m| m.0 as isize));
    let active_monitor = mon.unwrap_or_else(|| hdr_capture::window_monitor(h));
    let white = hdr_capture::displays().into_iter().find(|display| display.handle == active_monitor).and_then(|display| display.white);
    std::thread::spawn(move || -> Option<Img> {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED).ok()?;
            let r = (|| -> Result<Option<Img>> {
                let (dev, ctx, wdev) = capture_device()?;
                if !capture_supported()? {
                    return Ok(None);
                }
                let interop = capture_item_interop()?;
                let item: GraphicsCaptureItem = match mm {
                    Some(m) => interop.CreateForMonitor(HMONITOR(m as *mut c_void))?,
                    None => interop.CreateForWindow(HWND(hh as *mut c_void))?,
                };
                let format = if white.is_some() { hdr_capture::FP16 } else { hdr_capture::BGRA8 };
                let pool = capture_pool(&wdev, format, 1, item.Size()?)?;
                let ses = pool.CreateCaptureSession(&item)?;
                let _ = ses.SetIsCursorCaptureEnabled(false);
                let _ = ses.SetIsBorderRequired(false);
                ses.StartCapture()?;
                let mut f = None;
                for _ in 0..120 {
                    if let Ok(x) = pool.TryGetNextFrame() {
                        f = Some(x);
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                let mut out = None;
                if let Some(f) = f {
                    let access: IDirect3DDxgiInterfaceAccess = f.Surface()?.cast()?;
                    let tex: ID3D11Texture2D = access.GetInterface()?;
                    let mut d = D3D11_TEXTURE2D_DESC::default();
                    tex.GetDesc(&mut d);
                    let cs = f.ContentSize()?;
                    let (fw, fh) = (cs.Width.min(d.Width as i32), cs.Height.min(d.Height as i32));
                    // o quadro é a janela inteira (com a borda invisível) ou só a parte visível (EXTENDED_FRAME_BOUNDS)
                    let mut wr = efb;
                    if mm.is_none() {
                        let _ = GetWindowRect(HWND(hh as *mut c_void), &mut wr);
                    }
                    let mut s = RECT { left: 0, top: 0, right: efb.right - efb.left, bottom: efb.bottom - efb.top };
                    if fw == wr.right - wr.left && fh == wr.bottom - wr.top {
                        s = offset(s, efb.left - wr.left, efb.top - wr.top);
                    }
                    s = RECT { left: s.left.clamp(0, fw), right: s.right.clamp(0, fw), top: s.top.clamp(0, fh), bottom: s.bottom.clamp(0, fh) };
                    if let Some(white) = white.filter(|_| s.right - s.left >= 4 && s.bottom - s.top >= 4) {
                        let (w, h) = (s.right - s.left, s.bottom - s.top);
                        let mut pixels = Vec::new();
                        let mut mapper = hdr_capture::ToneMapper::new(&dev, &ctx)?;
                        mapper.convert(&tex, s, white, (w as u32, h as u32), mm.is_none(), false, &mut pixels)?;
                        out = Some(Img { w, h, px: pixels, alpha: mm.is_none() });
                    } else if s.right - s.left >= 4 && s.bottom - s.top >= 4 {
                        let sd = D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, MiscFlags: 0, MipLevels: 1, ArraySize: 1, ..d };
                        let mut stg = None;
                        dev.CreateTexture2D(&sd, None, Some(&mut stg))?;
                        let stg = stg.unwrap();
                        ctx.CopyResource(&stg, &tex);
                        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                        if ctx.Map(&stg, 0, D3D11_MAP_READ, 0, Some(&mut m)).is_ok() {
                            let (w_, h_) = (s.right - s.left, s.bottom - s.top);
                            let mut px = vec![0u8; (w_ * h_ * 4) as usize];
                            for y in 0..h_ as usize {
                                let src = (m.pData as *const u8).add((s.top as usize + y) * m.RowPitch as usize + s.left as usize * 4);
                                std::ptr::copy_nonoverlapping(src, px.as_mut_ptr().add(y * w_ as usize * 4), w_ as usize * 4);
                            }
                            ctx.Unmap(&stg, 0);
                            out = Some(Img { w: w_, h: h_, px, alpha: true });
                        }
                    }
                    let _ = f.Close();
                }
                let _ = ses.Close();
                let _ = pool.Close();
                Ok(out)
            })();
            RoUninitialize();
            r.ok().flatten()
        }
    })
    .join()
    .ok()
    .flatten()
}
/// cantos arredondados do Windows 11 (alfa direto)
fn corners(im: &mut Img, r: f32) {
    let rr_ = r.ceil() as i32;
    for y in 0..rr_.min(im.h) {
        for x in 0..rr_.min(im.w) {
            let (dx, dy) = (r - (x as f32 + 0.5), r - (y as f32 + 0.5));
            let al = (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            if al >= 1.0 {
                continue;
            }
            for xx in [x, im.w - 1 - x] {
                for yy in [y, im.h - 1 - y] {
                    let i = ((yy * im.w + xx) * 4 + 3) as usize;
                    im.px[i] = (im.px[i] as f32 * al).round() as u8;
                }
            }
        }
    }
}
fn erf(x: f32) -> f32 {
    // Abramowitz e Stegun 7.1.26 (o Rust estável não tem erf)
    let t = 1.0 / (1.0 + 0.3275911 * x.abs());
    let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * (-x * x).exp();
    if x >= 0.0 {
        y
    } else {
        -y
    }
}
/// perfil 1D do desfoque gaussiano de um intervalo [a, b] (a sombra de um retângulo é o produto de dois)
fn profile(n: i32, a_: f32, b: f32, sig: f32) -> Vec<f32> {
    let k = 1.0 / (sig * std::f32::consts::SQRT_2);
    (0..n).map(|i| 0.5 * (erf((i as f32 + 0.5 - a_) * k) - erf((i as f32 + 0.5 - b) * k))).collect()
}
/// a sombra das janelas do Mac em volta da foto (PNG transparente)
fn with_shadow(win: &Img, sc: f32) -> Img {
    let (sig, off) = (17.0 * sc, 13.0 * sc);
    let side = (2.6 * sig).ceil() as i32;
    let top = (side - off as i32).max(0);
    let bot = side + off as i32;
    let (ow, oh) = (win.w + 2 * side, win.h + top + bot);
    let mut px = vec![0u8; (ow * oh * 4) as usize];
    let (x0, x1, y0, y1) = (side as f32, (side + win.w) as f32, top as f32, (top + win.h) as f32);
    let (pxs, pys) = (profile(ow, x0 + 2.0 * sc, x1 - 2.0 * sc, sig), profile(oh, y0 + off, y1 + off, sig));
    let (qx, qy) = (profile(ow, x0, x1, 1.2 * sc), profile(oh, y0 + 0.5 * sc, y1 + 0.5 * sc, 1.2 * sc));
    for y in 0..oh {
        for x in 0..ow {
            let (a1, a2) = (0.48 * pxs[x as usize] * pys[y as usize], 0.28 * qx[x as usize] * qy[y as usize]);
            let as_ = 1.0 - (1.0 - a1) * (1.0 - a2);
            let (wx, wy) = (x - side, y - top);
            let s = (wx >= 0 && wy >= 0 && wx < win.w && wy < win.h).then(|| ((wy * win.w + wx) * 4) as usize);
            let aw = s.map(|i| win.px[i + 3] as f32 / 255.0).unwrap_or(0.0);
            let ao = aw + as_ * (1.0 - aw);
            if ao <= 0.0 {
                continue;
            }
            let d = ((y * ow + x) * 4) as usize;
            if let Some(i) = s {
                for k in 0..3 {
                    px[d + k] = (win.px[i + k] as f32 * aw / ao).round() as u8;
                }
            }
            px[d + 3] = (ao * 255.0).round() as u8;
        }
    }
    Img { w: ow, h: oh, px, alpha: true }
}
fn window_backdrop(image: Img, padding: i32, color: Option<[u8; 3]>) -> Img {
    if image.w <= 0 || image.h <= 0 || (padding == 0 && color.is_none()) {
        return image;
    }
    let (width, height) = (image.w + 2 * padding, image.h + 2 * padding);
    let mut px = vec![0; width as usize * height as usize * 4];
    if let Some(color) = color {
        for pixel in px.chunks_exact_mut(4) {
            pixel.copy_from_slice(&[color[0], color[1], color[2], 255]);
        }
    }
    let stride = image.w as usize * 4;
    for (row, source) in image.px.chunks_exact(stride).enumerate() {
        let offset = ((row + padding as usize) * width as usize + padding as usize) * 4;
        let dest = &mut px[offset..offset + stride];
        if let Some(color) = color {
            for (p, s) in dest.chunks_exact_mut(4).zip(source.chunks_exact(4)) {
                let a = if image.alpha { u32::from(s[3]) } else { 255 };
                for c in 0..3 {
                    p[c] = ((u32::from(s[c]) * a + u32::from(color[c]) * (255 - a) + 127) / 255) as u8;
                }
            }
        } else {
            dest.copy_from_slice(source);
            if !image.alpha {
                for alpha in dest[3..].iter_mut().step_by(4) {
                    *alpha = 255;
                }
            }
        }
    }
    Img { w: width, h: height, px, alpha: color.is_none() }
}
fn win11() -> bool {
    type Fn_ = unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32;
    unsafe {
        let nt = GetModuleHandleW(w!("ntdll.dll")).unwrap_or_default();
        let Some(f) = comum::windows::Win32::System::LibraryLoader::GetProcAddress(nt, s!("RtlGetVersion")) else { return false };
        let f: Fn_ = std::mem::transmute(f);
        let mut os = OSVERSIONINFOW { dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
        f(&mut os) == 0 && os.dwBuildNumber >= 22000
    }
}
fn window_image(h: HWND, efb: RECT, shot: Option<&Shot>, shadow: bool, sc: f32) -> Img {
    let (ex, st) = unsafe { (GetWindowLongW(h, GWL_EXSTYLE) as u32, GetWindowLongW(h, GWL_STYLE) as u32) };
    let layered = ex & WS_EX_LAYERED.0 != 0;
    let mut im = match wgc_capture(h, efb, None) {
        Some(mut im) => {
            if layered {
                // transparência de verdade: tira a pré-multiplicação
                for p in im.px.chunks_mut(4) {
                    let al = p[3] as u32;
                    if al > 0 && al < 255 {
                        for k in 0..3 {
                            p[k] = (p[k] as u32 * 255 / al).min(255) as u8;
                        }
                    }
                }
            } else {
                for i in (3..im.px.len()).step_by(4) {
                    im.px[i] = 255;
                }
            }
            im
        }
        None => match shot {
            // sem a captura do Windows: o pedaço da foto da tela
            Some(s) => crop(&s.img, offset(efb, -s.vr.left, -s.vr.top)),
            None => Img::default(),
        },
    };
    if im.w <= 0 {
        return im;
    }
    im.alpha = true;
    if win11() && unsafe { !IsZoomed(h).as_bool() } && !layered && st & (WS_CAPTION.0 | WS_THICKFRAME.0) != 0 {
        corners(&mut im, 8.0 * sc);
    }
    if shadow {
        im = with_shadow(&im, sc);
    }
    im
}

// ---------------------------------------------------------------- desenho (Direct2D)
fn fmt(px: f32, wt: DWRITE_FONT_WEIGHT) -> IDWriteTextFormat {
    let key = ((px * 10.0).round() as i32, wt.0);
    if let Some(f) = a().fonts.iter().find(|x| x.0 == key) {
        return f.1.clone();
    }
    let f = cjk::format(dw(), &a().family, wt, DWRITE_FONT_STYLE_NORMAL, px, idioma::locale()).expect("fonte");
    unsafe {
        let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    }
    a().fonts.push((key, f.clone()));
    f
}
fn text_w(s: &str, f: &IDWriteTextFormat) -> f32 {
    unsafe {
        let Ok(l) = dw().CreateTextLayout(&w(s), f, 4000.0, 100.0) else { return 0.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        let _ = l.GetMetrics(&mut m);
        m.widthIncludingTrailingWhitespace
    }
}
fn text(rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, s: &str, f: &IDWriteTextFormat, r: RectF, c: Cor, al: DWRITE_TEXT_ALIGNMENT) {
    unsafe {
        let _ = f.SetTextAlignment(al);
        br.SetColor(&c);
        rt.DrawText(&w(s), f, &r, br, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
    }
}
const LEAD: DWRITE_TEXT_ALIGNMENT = DWRITE_TEXT_ALIGNMENT_LEADING;

/// janela em camadas (miniatura, contagem regressiva): Direct2D num DIB e UpdateLayeredWindow
#[derive(Default)]
struct Layer {
    h: HWND,
    mdc: HDC,
    bm: HBITMAP,
    old: HGDIOBJ,
    bits: usize,
    w: i32,
    hh: i32,
    rt: Option<ID2D1DCRenderTarget>,
}
impl Layer {
    fn create(&mut self, cls: PCWSTR, proc_: WNDPROC, w_: i32, h: i32, ex: WINDOW_EX_STYLE) -> bool {
        unsafe {
            let hi: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let mut wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, ..Default::default() };
            if GetClassInfoExW(hi, cls, &mut wc).is_err() {
                wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: proc_, hInstance: hi, lpszClassName: cls, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
                RegisterClassExW(&wc);
            }
            self.h = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | ex, cls, w!(""), WS_POPUP, 0, 0, w_, h, None, None, hi, None).unwrap_or_default();
            self.w = w_;
            self.hh = h;
            self.mdc = CreateCompatibleDC(None);
            let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w_, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
            let mut bits: *mut c_void = std::ptr::null_mut();
            self.bm = CreateDIBSection(self.mdc, &bi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap_or_default();
            self.bits = bits as usize;
            self.old = SelectObject(self.mdc, self.bm);
            let props = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
            if let Ok(rt) = d2d().CreateDCRenderTarget(&props) {
                let rc = RECT { left: 0, top: 0, right: w_, bottom: h };
                let _ = rt.BindDC(self.mdc, &rc);
                self.rt = Some(rt);
            }
            !self.h.0.is_null() && !self.bm.is_invalid() && self.rt.is_some()
        }
    }
    fn show(&self, p: POINT, alpha: u8) {
        unsafe {
            let z = POINT::default();
            let sz = SIZE { cx: self.w, cy: self.hh };
            let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = UpdateLayeredWindow(self.h, None, Some(&p), Some(&sz), self.mdc, Some(&z), COLORREF(0), Some(&bf), ULW_ALPHA);
            if !IsWindowVisible(self.h).as_bool() {
                let _ = SetWindowPos(self.h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }
    }
    fn destroy(&mut self) {
        unsafe {
            self.rt = None;
            if !self.mdc.is_invalid() {
                SelectObject(self.mdc, self.old);
                let _ = DeleteDC(self.mdc);
                self.mdc = HDC::default();
            }
            if !self.bm.is_invalid() {
                let _ = DeleteObject(self.bm);
                self.bm = HBITMAP::default();
            }
            if !self.h.0.is_null() {
                let _ = DestroyWindow(self.h);
                self.h = HWND::default();
            }
        }
    }
}

// ---------------------------------------------------------------- som, nome do arquivo, entrega
fn shutter() {
    let p = wz(&install_dir().join("sons").join("mac").join("Screen_Capture.wav").to_string_lossy());
    unsafe {
        let _ = PlaySoundW(pc(&p), None, SND_FILENAME | SND_ASYNC | SND_NODEFAULT);
    }
}
fn known(id: &GUID, flags: KNOWN_FOLDER_FLAG) -> String {
    unsafe {
        match SHGetKnownFolderPath(id, flags, None) {
            Ok(p) => {
                let s = from_w(p.as_wide());
                CoTaskMemFree(Some(p.0 as *const c_void));
                s
            }
            Err(_) => String::new(),
        }
    }
}
fn dest_folder() -> String {
    let c = &a().cfg;
    if c.dest == 4 && !c.other.is_empty() && std::path::Path::new(&c.other).is_dir() {
        return c.other.clone();
    }
    if c.dest == 3 || c.dest == 4 {
        if let Ok(path) = capture_destination::default_folder(CaptureKind::Screenshot) {
            return path.to_string_lossy().into_owned();
        }
    }
    known(if c.dest == 1 { &FOLDERID_Documents } else { &FOLDERID_Desktop }, KNOWN_FOLDER_FLAG(0))
}
/// "Outro Local…": escolher a pasta
fn pick_other_folder(owner: HWND) -> bool {
    let current = dest_folder();
    let Some(folder) = capture_destination::pick_folder(owner, Some(std::path::Path::new(&current))) else { return false };
    if let Err(error) = capture_destination::validate_folder(&folder) {
        capture_error(&localized("Pasta indisponível.", "Folder unavailable.", "Dossier indisponible."), &error.to_string());
        return false;
    }
    a().cfg.other = folder.to_string_lossy().into_owned();
    true
}
/// a pasta da instalação atual (a do Shell, se estiver rodando), para abrir a Pré-Visualização e o Finder certos
fn app_dir() -> std::path::PathBuf {
    unsafe {
        if let Some(sh) = find_window("ShellMensagens") {
            let mut pid = 0;
            GetWindowThreadProcessId(sh, Some(&mut pid));
            if let Ok(pr) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid) {
                let mut b = [0u16; 520];
                let mut n = b.len() as u32;
                let ok = QueryFullProcessImageNameW(pr, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n).is_ok();
                let _ = CloseHandle(pr);
                if ok {
                    if let Some(d) = std::path::Path::new(&from_w(&b[..n as usize])).parent() {
                        if d.join("WacOSPreview.exe").exists() {
                            return d.to_path_buf();
                        }
                    }
                }
            }
        }
    }
    let me = exe_dir();
    if me.join("WacOSPreview.exe").exists() {
        return me;
    }
    let inst = install_dir().join("bin");
    if inst.join("WacOSPreview.exe").exists() {
        return inst;
    }
    me
}
fn open_shot(path: &str) {
    let pv = app_dir().join("WacOSPreview.exe");
    if pv.exists() {
        unsafe {
            let mut cmd = wz(&format!("\"{}\" --captura \"{path}\"", pv.display()));
            let (exe, dir) = (wz(&pv.to_string_lossy()), wz(&pv.parent().unwrap().to_string_lossy()));
            let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
            let mut pi = PROCESS_INFORMATION::default();
            if CreateProcessW(pc(&exe), PWSTR(cmd.as_mut_ptr()), None, None, FALSE, PROCESS_CREATION_FLAGS(0), None, pc(&dir), &si, &mut pi).is_ok() {
                let _ = AllowSetForegroundWindow(pi.dwProcessId);
                let _ = CloseHandle(pi.hThread);
                let _ = CloseHandle(pi.hProcess);
                return;
            }
        }
    }
    capture_error(&localized("Não foi possível abrir o editor de capturas.", "Couldn’t open the capture editor.", "Impossible d’ouvrir l’éditeur de captures."), path);
}
/// a ilha do Shell mostra "Captura feita" / "Captura copiada"
fn avisa_shell(clip: bool) {
    if let Some(sh) = find_window("ShellMensagens") {
        unsafe {
            let _ = PostMessageW(sh, reg_msg("ShellCapturaFeita"), WPARAM(clip as usize), LPARAM(0));
        }
    }
}
fn window_pid(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)); }
    pid
}

fn capture_application(pid: u32) -> Option<String> {
    unsafe {
        if pid == 0 || pid == GetCurrentProcessId() { return None; }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = vec![0u16; 32768];
        let mut length = path.len() as u32;
        let found = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length);
        let _ = CloseHandle(process);
        found.ok()?;
        let path = String::from_utf16_lossy(&path[..length as usize]);
        let app = Path::new(&path).file_stem()?.to_str()?;
        Some(app.to_owned())
    }
}

fn deliver(ims: &mut [Img], dpis: &[f32], clip: bool, wh: &Mon, retake: i32, source_pid: u32) {
    if ims.is_empty() || ims[0].w <= 0 {
        return;
    }
    shutter();
    if clip {
        if to_clipboard(&ims[0], dpis[0]) {
            avisa_shell(true);
        }
        return;
    }
    let mut first = String::new();
    let format = a().cfg.image_format;
    let quality = (format == ImageFormat::Jpeg).then(|| a().cfg.jpeg_quality);
    let application = capture_application(source_pid);
    for (im, dpi) in ims.iter().zip(dpis) {
        if im.w <= 0 {
            continue;
        }
        let file = match capture_destination::unique_screenshot_path(format) {
            Ok(file) => file,
            Err(error) => {
                capture_error(&localized("Não foi possível salvar a captura.", "Couldn’t save the screenshot.", "Impossible d’enregistrer la capture d’écran."), &error.to_string());
                break;
            }
        };
        let path = file.to_string_lossy();
        if save_image(im, *dpi, &path, quality) {
            history::remember_screenshot(&file, application.as_deref());
            let p = wz(&path);
            unsafe { SHChangeNotify(SHCNE_CREATE, SHCNF_PATHW | SHCNF_FLUSHNOWAIT, Some(p.as_ptr() as *const c_void), None) };
            if first.is_empty() {
                first = path.into_owned();
            }
        } else {
            let _ = std::fs::remove_file(&file);
            capture_error(&localized("Não foi possível salvar a captura.", "Couldn’t save the screenshot.", "Impossible d’enregistrer la capture d’écran."), &path);
            break;
        }
    }
    if !first.is_empty() && a().cfg.copiar {
        to_clipboard(&ims[0], dpis[0]);
    }
    if !first.is_empty() {
        avisa_shell(false);
    }
    if a().cfg.thumb && !first.is_empty() {
        if format == ImageFormat::Jpeg && ims[0].alpha {
            for pixel in ims[0].px.chunks_exact_mut(4) {
                let alpha = pixel[3];
                for channel in &mut pixel[..3] {
                    *channel = matte_white(*channel, alpha);
                }
                pixel[3] = 255;
            }
            ims[0].alpha = false;
        }
        show_preview(&ims[0], &first, wh, retake);
    }
}

// ---------------------------------------------------------------- capturas
#[derive(Clone, Copy, PartialEq)]
enum JobKind {
    Screens,
    Region,
    Window,
    Recording,
}
#[derive(Clone, Copy)]
struct Job {
    kind: JobKind,
    r: RECT,
    w: HWND,
    process: u32,
    source_pid: u32,
    mon: i32,
    clip: bool,
    shadow: bool,
    recording: RecordingOptions,
}
impl Default for Job {
    fn default() -> Self {
        Job { kind: JobKind::Screens, r: RECT::default(), w: HWND::default(), process: 0, source_pid: 0, mon: -1, clip: false, shadow: true, recording: RecordingOptions::default() }
    }
}
fn run(j: Job, frozen: Option<&Shot>) {
    if j.kind == JobKind::Recording {
        start_recording(j.r, j.w, j.process, j.recording);
        return;
    }
    let mut fresh = Shot::default();
    let mons = monitors();
    let shot: &Shot = match frozen {
        Some(s) => s,
        None => {
            if j.kind != JobKind::Window {
                unsafe {
                    let _ = DwmFlush();
                }
                if !snap(&mut fresh) {
                    return;
                }
            }
            &fresh
        }
    };
    let mut ims: Vec<Img> = Vec::new();
    let mut dpis: Vec<f32> = Vec::new();
    let mut wh = mon_index_at(&mons, center(&j.r));
    let pointer = |im: &mut Img, o: POINT| {
        if a().cfg.pointer {
            draw_pointer(im, o, shot.cur, shot.cur_pt);
        }
    };
    match j.kind {
        JobKind::Screens => {
            for (i, m) in mons.iter().enumerate() {
                if j.mon >= 0 && i as i32 != j.mon {
                    continue;
                }
                let mut im = crop(&shot.img, offset(m.rc, -shot.vr.left, -shot.vr.top));
                pointer(&mut im, POINT { x: m.rc.left, y: m.rc.top });
                ims.push(im);
                dpis.push(96.0 * m.sc);
            }
            // a miniatura vai para o monitor principal (ou o escolhido); o principal primeiro, como a numeração do Mac
            wh = if j.mon >= 0 { Some(j.mon as usize) } else { mon_index_at(&mons, POINT::default()) };
            if j.mon < 0 {
                if let Some(p) = mons.iter().position(|m| m.primary).filter(|&p| p > 0 && p < ims.len()) {
                    ims.swap(0, p);
                    dpis.swap(0, p);
                }
            }
        }
        JobKind::Region => {
            let mut im = crop(&shot.img, offset(j.r, -shot.vr.left, -shot.vr.top));
            pointer(&mut im, POINT { x: j.r.left, y: j.r.top });
            ims.push(im);
            dpis.push(wh.map(|i| 96.0 * mons[i].sc).unwrap_or(96.0));
        }
        JobKind::Window => {
            if unsafe { !IsWindow(j.w).as_bool() } {
                return;
            }
            let efb = efb_of(j.w);
            wh = mon_index_at(&mons, center(&efb));
            let sc = wh.map(|i| mons[i].sc).unwrap_or(1.0);
            let image = window_image(j.w, efb, frozen, j.shadow && a().cfg.window_shadow, sc);
            let backdrop = match a().cfg.window_background {
                1 => Some([255, 255, 255]),
                2 => Some([32, 30, 28]),
                _ => None,
            };
            ims.push(window_backdrop(image, (a().cfg.window_padding as f32 * sc).round() as i32, backdrop));
            dpis.push(96.0 * sc);
        }
        JobKind::Recording => unreachable!(),
    }
    let Some(wh) = wh.and_then(|i| mons.get(i)) else { return };
    let retake = match j.kind {
        JobKind::Screens => 3,
        JobKind::Region => 4,
        JobKind::Window => CAPTURE_WINDOW,
        JobKind::Recording => unreachable!(),
    };
    let source_pid = if j.kind == JobKind::Window { j.process }
        else if j.source_pid != 0 { j.source_pid }
        else { shot.source_pid };
    deliver(&mut ims, &dpis, j.clip, wh, retake, source_pid);
}

// ---------------------------------------------------------------- sessão interativa (Win+Shift+4 / 5)
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Screen,
    Window,
    Region,
}
#[derive(Clone, Copy, PartialEq)]
enum Drag {
    None,
    New,
    Move,
    Size,
    Bar,
    Click,
}
const B_CLOSE: usize = 0;
const B_SCREEN: usize = 1;
const B_WINDOW: usize = 2;
const B_REGION: usize = 3;
const B_RSCREEN: usize = 4;
const B_RWINDOW: usize = 5;
const B_RREGION: usize = 6;
const B_OPTIONS: usize = 7;
const B_CAPTURE: usize = 8;
const B_COUNT: usize = 9;

#[derive(Default)]
struct Ov {
    h: HWND,
    m: Mon,
    rt: Option<ID2D1RenderTarget>,
    hrt: Option<ID2D1HwndRenderTarget>,
    bmp: Option<ID2D1Bitmap>,
    dash: Option<ID2D1StrokeStyle>,
}
struct Sess {
    on: bool,
    bar: bool,
    clip: bool,
    force_file: bool,
    record: bool,
    special: Option<i32>,
    suppressed_thumb: Option<(String, bool)>,
    mode: Mode,
    shot: Shot,
    mons: Vec<Mon>,
    wins: Vec<WinItem>,
    hover: i32,
    drag: Drag,
    handle: i32,
    p0: POINT,
    cur: POINT,
    last: POINT,
    sel: RECT,
    sel0: RECT,
    has_sel: bool,
    moved: bool,
    space: bool,
    alt: bool,
    bar_ov: usize,
    btn: [RECT; B_COUNT],
    bar_rc: RECT,
    hot: i32,
    press: i32,
    kb: HHOOK,
}
impl Default for Sess {
    fn default() -> Self {
        Sess {
            on: false,
            bar: false,
            clip: false,
            force_file: false,
            record: false,
            special: None,
            suppressed_thumb: None,
            mode: Mode::Region,
            shot: Shot::default(),
            mons: Vec::new(),
            wins: Vec::new(),
            hover: -1,
            drag: Drag::None,
            handle: -1,
            p0: POINT::default(),
            cur: POINT::default(),
            last: POINT::default(),
            sel: RECT::default(),
            sel0: RECT::default(),
            has_sel: false,
            moved: false,
            space: false,
            alt: false,
            bar_ov: 0,
            btn: [RECT::default(); B_COUNT],
            bar_rc: RECT::default(),
            hot: -1,
            press: -1,
            kb: HHOOK::default(),
        }
    }
}
struct Count {
    l: Layer,
    j: Job,
    left: i32,
    sc: f32,
    pos: POINT,
}
#[allow(dead_code)]
#[derive(Default)]
struct Thumb {
    l: Layer,
    path: String,
    video: bool,
    retake: i32,
    sc: f32,
    home: POINT,
    phase: i32,
    t0: f64,
    stay_until: f64,
    off: f32,
    out_from: f32,
    alpha: u8,
    hover: bool,
    down: bool,
    swipe: bool,
    dragging: bool,
    decided: bool,
    down_pt: POINT,
    img_w: f32,
    img_h: f32,
    margin: f32,
    side: f32,
    duration: f64,
    close_button: bool,
    close_down: bool,
    action_down: Option<i32>,
    inset: f32,
    card_width: f32,
    footer: f32,
}

struct App {
    wic: IWICImagingFactory,
    family: String,
    fonts: Vec<((i32, i32), IDWriteTextFormat)>,
    cfg: Cfg,
    msg: HWND,
    wm_captura: u32,
    ov: Vec<Ov>,
    s: Sess,
    cross: HCURSOR,
    camera: HCURSOR,
    cursor_sc: f32,
    count: Option<Box<Count>>,
    recording: Option<ActiveRecording>,
    exit_after_recording: bool,
    thumb: Option<Box<Thumb>>,
    thumbnail_copies: Option<clipboard::ThumbnailCopies>,
    foto: bool,
}
static A: Global<Option<App>> = Global::new(None);
fn a() -> &'static mut App {
    A.get().as_mut().unwrap()
}
fn ss() -> &'static mut Sess {
    &mut a().s
}
fn now_ms() -> f64 {
    let (mut f, mut c) = (0i64, 0i64);
    unsafe {
        let _ = QueryPerformanceFrequency(&mut f);
        let _ = QueryPerformanceCounter(&mut c);
    }
    c as f64 * 1000.0 / f.max(1) as f64
}
fn sel_now() -> RECT {
    let s = ss();
    if s.drag == Drag::New {
        return a().cfg.preferences.drag(s.p0, s.cur, s.alt, s.shot.vr);
    }
    s.sel
}
fn cursor_from_px(px: &[u32], n: i32, hx: u32, hy: u32) -> HCURSOR {
    unsafe {
        let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: n, biHeight: -n, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let dc = GetDC(None);
        let mut bits: *mut c_void = std::ptr::null_mut();
        let col = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, None, 0);
        ReleaseDC(None, dc);
        let Ok(col) = col else { return LoadCursorW(None, IDC_CROSS).unwrap_or_default() };
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u32, px.len());
        let mask = CreateBitmap(n, n, 1, 1, None);
        let ii = ICONINFO { fIcon: FALSE, xHotspot: hx, yHotspot: hy, hbmMask: mask, hbmColor: col };
        let c = CreateIconIndirect(&ii);
        let _ = DeleteObject(mask);
        let _ = DeleteObject(col);
        c.map(|c| HCURSOR(c.0)).unwrap_or_else(|_| LoadCursorW(None, IDC_CROSS).unwrap_or_default())
    }
}
/// a mira do Mac: cruz fina preta com contorno branco
fn make_cross(sc: f32) -> HCURSOR {
    let r = 8.max((11.0 * sc).round() as i32);
    let n = 2 * r + 1;
    let mut px = vec![0u32; (n * n) as usize];
    let t = 1.max(sc.round() as i32);
    let o = 1.max(sc.round() as i32);
    let mut bx = |x0: i32, y0: i32, x1: i32, y1: i32, c: u32| {
        for y in y0.max(0)..=y1.min(n - 1) {
            for x in x0.max(0)..=x1.min(n - 1) {
                px[(y * n + x) as usize] = c;
            }
        }
    };
    let (a_, b) = (r - t / 2, r - t / 2 + t - 1);
    bx(a_ - o, 0, b + o, n - 1, 0xFFFFFFFF);
    bx(0, a_ - o, n - 1, b + o, 0xFFFFFFFF);
    bx(a_, o, b, n - 1 - o, 0xFF000000);
    bx(o, a_, n - 1 - o, b, 0xFF000000);
    cursor_from_px(&px, n, r as u32, r as u32)
}
/// o ponteiro de câmera do modo janela (o símbolo camera.fill com contorno branco)
fn make_camera(sc: f32) -> HCURSOR {
    let n = 24.max((30.0 * sc).round() as i32);
    unsafe {
        let mdc = CreateCompatibleDC(None);
        let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: n, biHeight: -n, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(colbmp) = CreateDIBSection(mdc, &bi, DIB_RGB_COLORS, &mut bits, None, 0) else { return LoadCursorW(None, IDC_HAND).unwrap_or_default() };
        let old = SelectObject(mdc, colbmp);
        let props = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
        let mut drawn = false;
        if let Ok(rt) = d2d().CreateDCRenderTarget(&props) {
            let rc = RECT { left: 0, top: 0, right: n, bottom: n };
            let _ = rt.BindDC(mdc, &rc);
            if let Ok(b) = rt.CreateSolidColorBrush(&col(1.0, 1.0, 1.0, 1.0), None) {
                rt.BeginDraw();
                rt.Clear(Some(&col(0.0, 0.0, 0.0, 0.0)));
                let m = 3.5 * sc;
                let caixa = rf(m, m, n as f32 - m, n as f32 - m);
                let rtb: ID2D1RenderTarget = rt.cast().unwrap();
                let bb: ID2D1Brush = b.cast().unwrap();
                // contorno branco: o símbolo branco deslocado em volta; por cima, cinza-escuro
                let d = 1.3 * sc;
                for (dx, dy) in [(-d, 0.0), (d, 0.0), (0.0, -d), (0.0, d), (-d, -d), (d, d), (-d, d), (d, -d)] {
                    drawn |= simbolo::draw(&rtb, "camera.fill", rf(caixa.left + dx, caixa.top + dy, caixa.right + dx, caixa.bottom + dy), &bb);
                }
                b.SetColor(&col(0.13, 0.13, 0.14, 1.0));
                simbolo::draw(&rtb, "camera.fill", caixa, &bb);
                let _ = rt.EndDraw(None, None);
            }
        }
        SelectObject(mdc, old);
        let _ = DeleteDC(mdc);
        if !drawn {
            let _ = DeleteObject(colbmp);
            return LoadCursorW(None, IDC_HAND).unwrap_or_default();
        }
        let mask = CreateBitmap(n, n, 1, 1, None);
        let ii = ICONINFO { fIcon: FALSE, xHotspot: (n / 2) as u32, yHotspot: (n / 2) as u32, hbmMask: mask, hbmColor: colbmp };
        let c = CreateIconIndirect(&ii);
        let _ = DeleteObject(mask);
        let _ = DeleteObject(colbmp);
        c.map(|c| HCURSOR(c.0)).unwrap_or_else(|_| LoadCursorW(None, IDC_HAND).unwrap_or_default())
    }
}
fn ensure_cursors() {
    let sc = unsafe { GetDpiForSystem() } as f32 / 96.0;
    if !a().cross.is_invalid() && a().cursor_sc == sc {
        return;
    }
    unsafe {
        if !a().cross.is_invalid() {
            let _ = DestroyCursor(a().cross);
        }
        if !a().camera.is_invalid() {
            let _ = DestroyCursor(a().camera);
        }
    }
    a().cross = make_cross(sc);
    a().camera = make_camera(sc);
    a().cursor_sc = sc;
}
fn invalidate_all() {
    for o in &a().ov {
        unsafe {
            let _ = InvalidateRect(o.h, None, FALSE);
        }
    }
}
fn layout_bar(m: &Mon) {
    let sc = m.sc;
    let (bh, pad, bw, ih, cw, sep) = (52.0 * sc, 8.0 * sc, 44.0 * sc, 38.0 * sc, 34.0 * sc, 17.0 * sc);
    let f = fmt(13.0 * sc, DWRITE_FONT_WEIGHT_NORMAL);
    let opt_w = text_w(&tr("Opções"), &f) + 34.0 * sc;
    let cap_w = text_w(&tr("Capturar"), &f).max(text_w(&record_label(), &f)) + 30.0 * sc;
    let total = pad + cw + sep + 3.0 * bw + sep + 3.0 * bw + sep + opt_w + 4.0 * sc + cap_w + pad;
    let cx = (m.rc.left + m.rc.right) as f32 / 2.0;
    let bottom = (m.rc.bottom as f32 - 120.0 * sc).min(m.work.bottom as f32 - 24.0 * sc);
    let mut x = cx - total / 2.0;
    let (y0, iy) = (bottom - bh, bottom - bh + (bh - ih) / 2.0);
    let s = ss();
    s.bar_rc = RECT { left: x as i32, top: y0 as i32, right: (x + total) as i32, bottom: bottom as i32 };
    let mut put = |b: usize, wd: f32, x: &mut f32| {
        s.btn[b] = RECT { left: *x as i32, top: iy as i32, right: (*x + wd) as i32, bottom: (iy + ih) as i32 };
        *x += wd;
    };
    x += pad;
    put(B_CLOSE, cw, &mut x);
    x += sep;
    for b in [B_SCREEN, B_WINDOW, B_REGION] {
        put(b, bw, &mut x);
    }
    x += sep;
    put(B_RSCREEN, bw, &mut x);
    put(B_RWINDOW, bw, &mut x);
    put(B_RREGION, bw, &mut x);
    x += sep;
    put(B_OPTIONS, opt_w, &mut x);
    x += 4.0 * sc;
    put(B_CAPTURE, cap_w, &mut x);
}
fn btn_enabled(b: usize) -> bool {
    match b {
        B_CAPTURE => match ss().mode {
            Mode::Screen => true,
            Mode::Region => ss().has_sel,
            Mode::Window => false,
        },
        _ => true,
    }
}
fn record_label() -> String {
    localized("Gravar", "Record", "Enregistrer")
}
fn mode_label(button: usize) -> Option<String> {
    let (pt, en, fr) = match button {
        B_SCREEN => ("Capturar a tela", "Capture screen", "Capturer l’écran"),
        B_WINDOW => ("Capturar uma janela", "Capture a window", "Capturer une fenêtre"),
        B_REGION => ("Capturar uma região", "Capture a region", "Capturer une zone"),
        B_RSCREEN => ("Gravar a tela", "Record screen", "Enregistrer l’écran"),
        B_RWINDOW => ("Gravar uma janela", "Record a window", "Enregistrer une fenêtre"),
        B_RREGION => ("Gravar uma região", "Record a region", "Enregistrer une zone"),
        _ => return None,
    };
    Some(localized(pt, en, fr))
}
/// -1 fora da barra, -2 o fundo dela, senão o botão
fn bar_hit(p: POINT) -> i32 {
    let s = ss();
    if !s.bar || !in_rc(&s.bar_rc, p) {
        return -1;
    }
    s.btn.iter().position(|r| in_rc(r, p)).map(|b| b as i32).unwrap_or(-2)
}
fn handle_points(r: &RECT) -> [POINT; 8] {
    let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    let p = |x, y| POINT { x, y };
    [p(r.left, r.top), p(cx, r.top), p(r.right, r.top), p(r.right, cy), p(r.right, r.bottom), p(cx, r.bottom), p(r.left, r.bottom), p(r.left, cy)]
}
fn handle_hit(p: POINT) -> i32 {
    let s = ss();
    if !s.bar || !s.has_sel || s.mode != Mode::Region {
        return -1;
    }
    let sc = mon_index_at(&s.mons, p).map(|i| s.mons[i].sc).unwrap_or(1.0);
    let tol = (9.0 * sc).round() as i32;
    handle_points(&s.sel).iter().position(|h| (p.x - h.x).abs() <= tol && (p.y - h.y).abs() <= tol).map(|i| i as i32).unwrap_or(-1)
}
fn window_at(p: POINT) -> i32 {
    ss().wins.iter().position(|w| in_rc(&w.r, p)).map(|i| i as i32).unwrap_or(-1)
}
fn cursor_now() -> HCURSOR {
    let s = ss();
    let c = |id: PCWSTR| unsafe { LoadCursorW(None, id).unwrap_or_default() };
    if s.drag == Drag::Bar || (s.drag == Drag::None && bar_hit(s.cur) != -1) {
        return c(IDC_ARROW);
    }
    if s.mode != Mode::Region {
        return a().camera;
    }
    let h = match s.drag {
        Drag::Size => s.handle,
        Drag::None => handle_hit(s.cur),
        _ => -1,
    };
    if h >= 0 {
        return c([IDC_SIZENWSE, IDC_SIZENS, IDC_SIZENESW, IDC_SIZEWE][(h % 4) as usize]);
    }
    if s.drag == Drag::Move || (s.drag == Drag::None && s.bar && s.has_sel && in_rc(&s.sel, s.cur)) {
        return c(IDC_SIZEALL);
    }
    a().cross
}
unsafe fn draw_icon(rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, dash: Option<&ID2D1StrokeStyle>, b: usize, c: Ponto, sc: f32, alpha: f32) {
    let white = col(0.93, 0.93, 0.94, alpha);
    br.SetColor(&white);
    let lw = 1.35 * sc;
    let rrr = |w_: f32, h: f32, dx: f32, dy: f32| rr(rf(c.x - w_ / 2.0 + dx, c.y - h / 2.0 + dy, c.x + w_ / 2.0 + dx, c.y + h / 2.0 + dy), 2.0 * sc, 2.0 * sc);
    match b {
        B_CLOSE => {
            br.SetColor(&col(1.0, 1.0, 1.0, 0.22 * alpha));
            rt.FillEllipse(&ell(c, 8.5 * sc, 8.5 * sc), br);
            br.SetColor(&white);
            let k = 3.3 * sc;
            rt.DrawLine(pt(c.x - k, c.y - k), pt(c.x + k, c.y + k), br, 1.5 * sc, None);
            rt.DrawLine(pt(c.x + k, c.y - k), pt(c.x - k, c.y + k), br, 1.5 * sc, None);
        }
        B_SCREEN => {
            rt.DrawRoundedRectangle(&rrr(24.0 * sc, 17.0 * sc, 0.0, 0.0), br, lw, None);
            rt.FillRoundedRectangle(&rrr(17.0 * sc, 10.0 * sc, 0.0, 0.0), br);
        }
        B_WINDOW => {
            rt.DrawRoundedRectangle(&rrr(24.0 * sc, 17.0 * sc, 0.0, 0.0), br, lw, None);
            rt.DrawRoundedRectangle(&rrr(14.0 * sc, 9.5 * sc, 0.0, 0.5 * sc), br, 1.1 * sc, None);
            rt.FillRectangle(&rf(c.x - 7.0 * sc, c.y - 4.25 * sc, c.x + 7.0 * sc, c.y - 1.5 * sc), br);
        }
        B_REGION => rt.DrawRoundedRectangle(&rrr(24.0 * sc, 17.0 * sc, 0.0, 0.0), br, lw, dash),
        _ => {
            rt.DrawRoundedRectangle(&rrr(24.0 * sc, 17.0 * sc, 0.0, 0.0), br, lw, if b == B_RREGION { dash } else { None });
            if b == B_RWINDOW {
                rt.DrawRoundedRectangle(&rrr(15.0 * sc, 10.0 * sc, -1.5 * sc, -1.0 * sc), br, lw, None);
                rt.DrawLine(pt(c.x - 8.5 * sc, c.y - 3.5 * sc), pt(c.x + 5.5 * sc, c.y - 3.5 * sc), br, lw, None);
            }
            rt.FillEllipse(&ell(pt(c.x + 9.0 * sc, c.y + 6.0 * sc), 4.6 * sc, 4.6 * sc), br);
            br.SetColor(&col(0.16, 0.16, 0.17, alpha));
            rt.FillEllipse(&ell(pt(c.x + 9.0 * sc, c.y + 6.0 * sc), 2.4 * sc, 2.4 * sc), br);
        }
    }
}
unsafe fn draw_bar(rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, o: &Ov) {
    let s = ss();
    let (sc, ox, oy) = (o.m.sc, o.m.rc.left as f32, o.m.rc.top as f32);
    let l = |r: &RECT| rf(r.left as f32 - ox, r.top as f32 - oy, r.right as f32 - ox, r.bottom as f32 - oy);
    let bar = l(&s.bar_rc);
    for i in (1..=4).rev() {
        br.SetColor(&col(0.0, 0.0, 0.0, 0.05));
        let g = i as f32 * 2.5 * sc;
        rt.FillRoundedRectangle(&rr(rf(bar.left - g, bar.top - g + 3.0 * sc, bar.right + g, bar.bottom + g + 3.0 * sc), 12.0 * sc + g, 12.0 * sc + g), br);
    }
    br.SetColor(&col(0.15, 0.15, 0.16, 0.94));
    rt.FillRoundedRectangle(&rr(bar, 12.0 * sc, 12.0 * sc), br);
    br.SetColor(&col(1.0, 1.0, 1.0, 0.13));
    rt.DrawRoundedRectangle(&rr(inflate(bar, -0.5), 12.0 * sc, 12.0 * sc), br, 1.0, None);
    for after in [B_CLOSE, B_REGION, B_RREGION] {
        let x = (l(&s.btn[after]).right + l(&s.btn[after + 1]).left) / 2.0;
        br.SetColor(&col(1.0, 1.0, 1.0, 0.18));
        rt.FillRectangle(&rf(x - 0.5 * sc, bar.top + 14.0 * sc, x + 0.5 * sc, bar.bottom - 14.0 * sc), br);
    }
    let f13 = fmt(13.0 * sc, DWRITE_FONT_WEIGHT_NORMAL);
    for b in 0..B_COUNT {
        let r = l(&s.btn[b]);
        let en = btn_enabled(b);
        let selected = b == match (s.mode, s.record) {
            (Mode::Screen, false) => B_SCREEN,
            (Mode::Window, false) => B_WINDOW,
            (Mode::Region, false) => B_REGION,
            (Mode::Screen, true) => B_RSCREEN,
            (Mode::Window, true) => B_RWINDOW,
            (Mode::Region, true) => B_RREGION,
        };
        let hot = en && s.hot == b as i32;
        let down = en && s.press == b as i32 && hot;
        let mut al = if selected {
            0.24
        } else if down {
            0.2
        } else if hot {
            0.1
        } else {
            0.0
        };
        if b == B_CAPTURE && en {
            al = if down {
                0.3
            } else if hot {
                0.24
            } else {
                0.16
            };
        }
        if al > 0.0 && b != B_CLOSE {
            br.SetColor(&col(1.0, 1.0, 1.0, al));
            rt.FillRoundedRectangle(&rr(rf(r.left + sc, r.top, r.right - sc, r.bottom), 7.0 * sc, 7.0 * sc), br);
        }
        let c = pt((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
        let a_ = if !en {
            0.32
        } else if b == B_CLOSE && !hot {
            0.85
        } else {
            1.0
        };
        match b {
            B_OPTIONS => {
                text(rt, br, &tr("Opções"), &f13, rf(r.left + 12.0 * sc, r.top, r.right, r.bottom), col(0.93, 0.93, 0.94, a_), LEAD);
                br.SetColor(&col(0.93, 0.93, 0.94, a_));
                let (x, k) = (r.right - 15.0 * sc, 3.2 * sc);
                rt.DrawLine(pt(x - k, c.y - k / 2.0), pt(x, c.y + k / 2.0), br, 1.4 * sc, None);
                rt.DrawLine(pt(x, c.y + k / 2.0), pt(x + k, c.y - k / 2.0), br, 1.4 * sc, None);
            }
            B_CAPTURE => {
                let label = if s.record { record_label() } else { tr("Capturar") };
                text(rt, br, &label, &f13, r, col(0.95, 0.95, 0.96, if en { 1.0 } else { 0.32 }), DWRITE_TEXT_ALIGNMENT_CENTER);
            }
            _ => draw_icon(rt, br, o.dash.as_ref(), b, c, sc, a_),
        }
    }
    let shown_mode = if s.hot >= B_SCREEN as i32 && s.hot <= B_RREGION as i32 {
        s.hot as usize
    } else {
        match (s.mode, s.record) {
            (Mode::Screen, false) => B_SCREEN,
            (Mode::Window, false) => B_WINDOW,
            (Mode::Region, false) => B_REGION,
            (Mode::Screen, true) => B_RSCREEN,
            (Mode::Window, true) => B_RWINDOW,
            (Mode::Region, true) => B_RREGION,
        }
    };
    if let Some(label) = mode_label(shown_mode) {
        let w = text_w(&label, &f13) + 22.0 * sc;
        let center = (bar.left + bar.right) / 2.0;
        let area = rf(center - w / 2.0, bar.top - 37.0 * sc, center + w / 2.0, bar.top - 9.0 * sc);
        br.SetColor(&col(0.12, 0.12, 0.14, 0.93));
        rt.FillRoundedRectangle(&rr(area, 7.0 * sc, 7.0 * sc), br);
        text(rt, br, &label, &f13, area, col(0.96, 0.96, 0.97, 1.0), DWRITE_TEXT_ALIGNMENT_CENTER);
    }
}
unsafe fn draw_label(rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, o: &Ov) {
    let s = ss();
    let (sc, ox, oy) = (o.m.sc, o.m.rc.left as f32, o.m.rc.top as f32);
    let (a_, b) = if (s.drag == Drag::New && s.moved) || (s.bar && s.has_sel) {
        let r = sel_now();
        (r.right - r.left, r.bottom - r.top)
    } else {
        (s.cur.x - o.m.rc.left, s.cur.y - o.m.rc.top)
    };
    let t = [format!("{a_} × {b}px")];
    let f = fmt(11.5 * sc, DWRITE_FONT_WEIGHT_MEDIUM);
    let wd = text_w(&t[0], &f) + 2.0 * sc;
    let lh = 14.0 * sc;
    let mut x = s.cur.x as f32 - ox + 13.0 * sc;
    let mut y = s.cur.y as f32 - oy + 4.0 * sc;
    let (ww, hh) = ((o.m.rc.right - o.m.rc.left) as f32, (o.m.rc.bottom - o.m.rc.top) as f32);
    if x + wd > ww - 2.0 * sc {
        x = s.cur.x as f32 - ox - 13.0 * sc - wd;
    }
    if y + 2.0 * lh > hh - 2.0 * sc {
        y = s.cur.y as f32 - oy - 4.0 * sc - 2.0 * lh;
    }
    for (i, ti) in t.iter().enumerate() {
        let r = rf(x, y + i as f32 * lh, x + wd + 4.0 * sc, y + (i + 1) as f32 * lh);
        for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (1.0, 1.0)] {
            let k = sc * 0.8;
            text(rt, br, ti, &f, rf(r.left + dx * k, r.top + dy * k, r.right + dx * k, r.bottom + dy * k), col(0.0, 0.0, 0.0, 0.55), LEAD);
        }
        text(rt, br, ti, &f, r, col(1.0, 1.0, 1.0, 1.0), LEAD);
    }
}
unsafe fn draw_loupe(rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, o: &Ov) {
    let Some(bitmap) = &o.bmp else { return };
    let sc = o.m.sc;
    let (width, height) = ((o.m.rc.right - o.m.rc.left) as f32, (o.m.rc.bottom - o.m.rc.top) as f32);
    let side = 112.0 * sc;
    let source_side = 24.0;
    if width < side + 16.0 || height < side + 16.0 || width < source_side || height < source_side {
        return;
    }
    let cx = (ss().cur.x - o.m.rc.left) as f32;
    let cy = (ss().cur.y - o.m.rc.top) as f32;
    let sx = (cx - source_side / 2.0).clamp(0.0, width - source_side);
    let sy = (cy - source_side / 2.0).clamp(0.0, height - source_side);
    let x = if cx + side + 22.0 * sc < width { cx + 22.0 * sc } else { cx - side - 22.0 * sc };
    let y = if cy - side - 12.0 * sc >= 0.0 { cy - side - 12.0 * sc } else { cy + 24.0 * sc };
    let (x, y) = (x.clamp(5.0, width - side - 5.0), y.clamp(5.0, height - side - 5.0));
    let loupe = rf(x, y, x + side, y + side);
    br.SetColor(&col(0.09, 0.09, 0.10, 0.95));
    rt.FillRoundedRectangle(&rr(inflate(loupe, 4.0 * sc), 8.0 * sc, 8.0 * sc), br);
    rt.DrawBitmap(bitmap, Some(&loupe), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
        Some(&rf(sx, sy, sx + source_side, sy + source_side)));
    let px = side / source_side;
    let (mx, my) = (x + (cx - sx) * px, y + (cy - sy) * px);
    br.SetColor(&col(0.1, 0.38, 0.95, 1.0));
    rt.DrawRectangle(&rf(mx, my, mx + px, my + px), br, 1.5 * sc, None);
}
fn create_target(o: &mut Ov) -> bool {
    if o.rt.is_some() {
        return true;
    }
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(o.h, &mut rc);
        let props = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
        let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd: o.h, pixelSize: D2D_SIZE_U { width: rc.right as u32, height: rc.bottom as u32 }, presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY };
        let Ok(h) = d2d().CreateHwndRenderTarget(&props, &hp) else { return false };
        o.rt = h.cast().ok();
        o.hrt = Some(h);
        make_dash(o);
    }
    true
}
fn make_dash(o: &mut Ov) {
    if o.dash.is_none() {
        let sp = D2D1_STROKE_STYLE_PROPERTIES { dashStyle: D2D1_DASH_STYLE_CUSTOM, miterLimit: 10.0, ..Default::default() };
        o.dash = unsafe { d2d().CreateStrokeStyle(&sp, Some(&[2.2, 1.6])).ok() };
    }
}
/// a foto congelada do monitor vira o bitmap do fundo
fn upload(o: &mut Ov) {
    let s = ss();
    let Some(rt) = o.rt.clone() else { return };
    if s.shot.img.w <= 0 {
        return;
    }
    let (w_, h) = (o.m.rc.right - o.m.rc.left, o.m.rc.bottom - o.m.rc.top);
    let off = (((o.m.rc.top - s.shot.vr.top) * s.shot.img.w + (o.m.rc.left - s.shot.vr.left)) * 4) as usize;
    let src = s.shot.img.px[off..].as_ptr();
    let pitch = s.shot.img.w as u32 * 4;
    unsafe {
        if let Some(b) = &o.bmp {
            let sz = b.GetPixelSize();
            if sz.width as i32 == w_ && sz.height as i32 == h && b.CopyFromMemory(None, src as *const c_void, pitch).is_ok() {
                return;
            }
        }
        let bp = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE }, dpiX: 96.0, dpiY: 96.0 };
        o.bmp = rt.CreateBitmap(D2D_SIZE_U { width: w_ as u32, height: h as u32 }, Some(src as *const c_void), pitch, &bp).ok();
    }
}
unsafe fn render_into(rt: &ID2D1RenderTarget, o: &Ov, is_bar: bool) {
    let s = ss();
    rt.SetTransform(&mat::ident());
    let (ww, hh, sc) = ((o.m.rc.right - o.m.rc.left) as f32, (o.m.rc.bottom - o.m.rc.top) as f32, o.m.sc);
    let (ox, oy) = (o.m.rc.left as f32, o.m.rc.top as f32);
    match &o.bmp {
        Some(b) => rt.DrawBitmap(b, Some(&rf(0.0, 0.0, ww, hh)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None),
        None => rt.Clear(Some(&col(0.0, 0.0, 0.0, 1.0))),
    }
    if !s.on {
        return;
    }
    let Ok(br) = rt.CreateSolidColorBrush(&col(1.0, 1.0, 1.0, 1.0), None) else { return };
    if s.record && s.mode == Mode::Screen {
        if in_rc(&o.m.rc, s.cur) {
            br.SetColor(&col(1.0, 0.30, 0.34, 0.95));
            rt.DrawRectangle(&rf(2.0 * sc, 2.0 * sc, ww - 2.0 * sc, hh - 2.0 * sc), &br, 3.0 * sc, None);
        } else {
            br.SetColor(&col(0.0, 0.0, 0.0, 0.37));
            rt.FillRectangle(&rf(0.0, 0.0, ww, hh), &br);
        }
    }
    let show_sel = s.mode == Mode::Region && ((s.drag == Drag::New && s.moved) || (s.bar && s.has_sel));
    if show_sel {
        let r = sel_now();
        let f = rf(r.left as f32 - ox, r.top as f32 - oy, r.right as f32 - ox, r.bottom as f32 - oy);
        let (l, rr_, t, b) = (f.left.clamp(0.0, ww), f.right.clamp(0.0, ww), f.top.clamp(0.0, hh), f.bottom.clamp(0.0, hh));
        br.SetColor(&col(0.0, 0.0, 0.0, if s.bar { 0.42 } else { 0.32 }));
        rt.FillRectangle(&rf(0.0, 0.0, ww, t), &br);
        rt.FillRectangle(&rf(0.0, b, ww, hh), &br);
        rt.FillRectangle(&rf(0.0, t, l, b), &br);
        rt.FillRectangle(&rf(rr_, t, ww, b), &br);
        if rr_ > l && b > t {
            br.SetColor(&col(1.0, 1.0, 1.0, 0.85));
            rt.DrawRectangle(&inflate(f, -0.5), &br, 1.0, None);
        }
        if s.bar {
            for p in handle_points(&r) {
                let e = ell(pt(p.x as f32 - ox, p.y as f32 - oy), 4.5 * sc, 4.5 * sc);
                br.SetColor(&col(1.0, 1.0, 1.0, 1.0));
                rt.FillEllipse(&e, &br);
                br.SetColor(&col(0.0, 0.0, 0.0, 0.35));
                rt.DrawEllipse(&e, &br, 1.0, None);
            }
        }
    }
    if s.mode == Mode::Window && s.hover >= 0 && (s.hover as usize) < s.wins.len() {
        let r = s.wins[s.hover as usize].r;
        br.SetColor(&col(0.30, 0.56, 1.0, 0.30));
        rt.FillRectangle(&rf(r.left as f32 - ox, r.top as f32 - oy, r.right as f32 - ox, r.bottom as f32 - oy), &br);
    }
    if s.mode == Mode::Region && in_rc(&o.m.rc, s.cur) && bar_hit(s.cur) == -1 {
        if a().cfg.preferences.loupe {
            draw_loupe(rt, &br, o);
        }
        draw_label(rt, &br, o);
    }
    if s.bar && is_bar {
        draw_bar(rt, &br, o);
    }
}
fn render(i: usize) {
    let o = &mut a().ov[i];
    if !create_target(o) {
        return;
    }
    if o.bmp.is_none() {
        upload(o);
    }
    let o = &a().ov[i];
    let Some(rt) = o.rt.clone() else { return };
    let is_bar = i == ss().bar_ov;
    unsafe {
        rt.BeginDraw();
        render_into(&rt, o, is_bar);
        if let Err(e) = rt.EndDraw(None, None) {
            if e.code() == D2DERR_RECREATE_TARGET {
                let o = &mut a().ov[i];
                o.bmp = None;
                o.rt = None;
                o.hrt = None;
                let _ = InvalidateRect(o.h, None, FALSE);
            }
        }
    }
}
fn destroy_overlays() {
    for o in a().ov.drain(..) {
        if !o.h.0.is_null() {
            unsafe {
                let _ = DestroyWindow(o.h);
            }
        }
    }
}
fn ensure_overlays(ms: &[Mon]) {
    let same = ms.len() == a().ov.len() && ms.iter().zip(a().ov.iter()).all(|(m, o)| m.rc == o.m.rc && m.sc == o.m.sc);
    if same {
        for (m, o) in ms.iter().zip(a().ov.iter_mut()) {
            o.m = *m;
        }
        return;
    }
    destroy_overlays();
    unsafe {
        let hi: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let mut wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, ..Default::default() };
        if GetClassInfoExW(hi, w!("SequoiaCapturaTela"), &mut wc).is_err() {
            wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(ov_proc), hInstance: hi, lpszClassName: w!("SequoiaCapturaTela"), style: CS_DBLCLKS, ..Default::default() };
            RegisterClassExW(&wc);
        }
        for m in ms {
            let h = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("SequoiaCapturaTela"), w!("Captura de Tela"), WS_POPUP, m.rc.left, m.rc.top, m.rc.right - m.rc.left, m.rc.bottom - m.rc.top, None, None, hi, None).unwrap_or_default();
            let t = BOOL(1);
            let _ = DwmSetWindowAttribute(h, DWMWA_TRANSITIONS_FORCEDISABLED, &t as *const _ as *const c_void, 4);
            let corner = 1i32; // sem cantos arredondados
            let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const c_void, 4);
            a().ov.push(Ov { h, m: *m, ..Default::default() });
        }
    }
    for o in a().ov.iter_mut() {
        create_target(o);
    }
}
unsafe extern "system" fn kb_proc(c: i32, w_: WPARAM, l: LPARAM) -> LRESULT {
    if c == HC_ACTION as i32 && A.get().is_some() && ss().on && !ctxmenu::is_open() && !capture_preferences::prompting() {
        let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
        let down = k.flags.0 & LLKHF_UP.0 == 0;
        let vk = k.vkCode as u16;
        if vk == VK_ESCAPE.0 || vk == VK_SPACE.0 || vk == VK_RETURN.0 {
            let _ = PostMessageW(a().msg, WM_APP_KEY, WPARAM(vk as usize), LPARAM(down as isize));
            return LRESULT(1);
        }
        if vk == VK_LMENU.0 || vk == VK_RMENU.0 || vk == VK_MENU.0 {
            ss().alt = down;
            let _ = PostMessageW(a().msg, WM_APP_KEY, WPARAM(VK_MENU.0 as usize), LPARAM(down as isize));
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, c, w_, l)
}
fn end_session() {
    let s = ss();
    if !s.on {
        return;
    }
    s.on = false;
    unsafe {
        if !s.kb.is_invalid() {
            let _ = UnhookWindowsHookEx(s.kb);
            s.kb = HHOOK::default();
        }
        if !GetCapture().0.is_null() {
            let _ = ReleaseCapture();
        }
        for o in &a().ov {
            let _ = ShowWindow(o.h, SW_HIDE);
        }
    }
    s.wins.clear();
    s.drag = Drag::None;
    s.shot = Shot::default(); // a foto congelada da tela (~20 MB) não fica na memória do residente
}
fn cancel_session() {
    let thumb = ss().suppressed_thumb.take();
    end_session();
    if let Some((path, video)) = thumb {
        restore_preview(std::path::Path::new(&path), video);
    }
}
fn launch(mut j: Job) {
    let s = ss();
    j.source_pid = if j.kind == JobKind::Region {
        s.wins.get(window_at(center(&j.r)) as usize).map_or(s.shot.source_pid, |window| window.pid)
    } else {
        s.shot.source_pid
    };
    if let Some(kind) = s.special {
        let clip = s.clip || (!s.force_file && a().cfg.dest == 2);
        let shot = std::mem::take(&mut s.shot);
        let monitor = mon_index_at(&s.mons, center(&j.r)).and_then(|index| s.mons.get(index)).copied();
        end_session();
        if matches!(kind, EXTRACT_TEXT | SCAN_QR) {
            let image = crop(&shot.img, offset(j.r, -shot.vr.left, -shot.vr.top));
            analyze_selection(image, kind == SCAN_QR);
        } else if let Some(monitor) = monitor {
            let axis = if kind == SCROLL_VERTICAL { scroll_capture::Axis::Vertical } else { scroll_capture::Axis::Horizontal };
            scroll_capture::start(j.r, monitor, axis, clip);
        }
        return;
    }
    if s.record {
        j.kind = JobKind::Recording;
        j.recording = a().cfg.recording;
    } else {
        let destination = capture_destination::png_destination().0;
        j.clip = j.clip || s.clip || (!s.force_file && (unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } < 0 || destination == 2));
    }
    let timer = if s.bar || s.record { a().cfg.timer } else { 0 };
    if s.bar {
        if !s.record {
            a().cfg.mode = match s.mode {
                Mode::Screen => 0,
                Mode::Window => 1,
                Mode::Region => 2,
            };
        }
        if s.has_sel {
            a().cfg.sel = s.sel;
            a().cfg.has_sel = true;
        }
        save_cfg(false);
    }
    let shot = std::mem::take(&mut s.shot);
    end_session();
    if timer > 0 {
        start_countdown(j, timer);
        return;
    }
    run(j, Some(&shot));
}
fn analyze_selection(image: Img, qr: bool) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::os::windows::process::CommandExt;

    if image.w <= 0 || image.h <= 0 {
        return;
    }
    let exe = app_dir().join("WacOSPreview.exe");
    let flag = if qr { "--capture-qr" } else { "--capture-text" };
    match Command::new(exe).arg(flag)
        .stdin(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn() {
        Ok(mut child) => {
            unsafe { let _ = AllowSetForegroundWindow(child.id()); }
            std::thread::spawn(move || {
                if let Some(mut pipe) = child.stdin.take() {
                    let _ = pipe.write_all(&(image.w as u32).to_le_bytes())
                        .and_then(|_| pipe.write_all(&(image.h as u32).to_le_bytes()))
                        .and_then(|_| pipe.write_all(&image.px));
                }
                let _ = child.wait();
            });
        }
        Err(error) => capture_error(
            &localized("Não foi possível analisar a captura.", "Could not analyze the capture.", "Impossible d’analyser la capture."),
            &error.to_string(),
        ),
    }
}
fn capture_now() {
    let s = ss();
    let j = match s.mode {
        Mode::Region if s.has_sel => Job { kind: JobKind::Region, r: s.sel, ..Default::default() },
        Mode::Screen if s.record => Job { kind: JobKind::Recording, r: a().ov[s.bar_ov].m.rc, ..Default::default() },
        Mode::Screen => Job { kind: JobKind::Screens, mon: -1, ..Default::default() },
        _ => return,
    };
    launch(j);
}
fn default_sel() -> RECT {
    let s = ss();
    mon_index_at(&s.mons, s.cur).and_then(|i| s.mons.get(i)).or_else(|| s.mons.iter().find(|m| m.primary)).map(|m| {
        let (w_, h) = ((m.rc.right - m.rc.left) / 2, (m.rc.bottom - m.rc.top) / 2);
        let (x, y) = ((m.rc.left + m.rc.right - w_) / 2, (m.rc.top + m.rc.bottom - h) / 2 - h / 6);
        RECT { left: x, top: y, right: x + w_, bottom: y + h }
    })
    .unwrap_or(RECT { left: 0, top: 0, right: 400, bottom: 300 })
}
fn show_options() {
    use ctxmenu::Item;
    const JPEG_PRESETS: [u8; 7] = [50, 65, 75, 85, 90, 95, 100];
    (a().cfg.dest, a().cfg.other) = capture_destination::png_destination();
    let c = a().cfg.clone();
    let mut items = if ss().record {
        let sound = c.recording.audio;
        let quality = c.recording.quality;
        vec![
            Item::new(localized("Áudio", "Audio", "Audio"), 0).disabled(true),
            Item::new(localized("Sem áudio", "No audio", "Sans audio"), 401).checked(c.recording.gif || sound == RecordingAudio::Off).disabled(c.recording.gif),
            Item::new(localized("Microfone", "Microphone", "Microphone"), 402).checked(!c.recording.gif && sound == RecordingAudio::Microphone).disabled(c.recording.gif),
            Item::new(localized("Som do sistema", "System audio", "Son du système"), 403).checked(!c.recording.gif && sound == RecordingAudio::System).disabled(c.recording.gif),
            Item::new(localized("Microfone e som do sistema", "Microphone and system audio", "Microphone et son du système"), 407).checked(!c.recording.gif && sound == RecordingAudio::MicrophoneAndSystem).disabled(c.recording.gif),
            Item::sep(),
            Item::new(localized("Registrar cursor e cliques para edição", "Track pointer and clicks for editing", "Suivre le pointeur et les clics pour le montage"), 408).checked(!c.recording.gif && c.recording.pointer).disabled(c.recording.gif),
            Item::new(localized("Câmera editável no Studio", "Editable camera in Studio", "Caméra modifiable dans Studio"), 409).checked(!c.recording.gif && c.recording.camera).disabled(c.recording.gif),
            Item::new(localized("Escolher câmera…", "Choose camera…", "Choisir la caméra…"), 417).disabled(c.recording.gif),
            Item::new(localized("Mostrar atalhos usados", "Show keyboard shortcuts used", "Afficher les raccourcis utilisés"), 410).checked(c.recording.keys),
            Item::new(localized("Modo de apresentação", "Presentation mode", "Mode présentation"), 411).checked(c.recording.presentation),
            Item::sep(),
            Item::new(localized("Qualidade", "Quality", "Qualité"), 0).disabled(true),
            Item::new(localized("Até 1080p", "Up to 1080p", "Jusqu’à 1080p"), 405).checked(!c.recording.gif && quality == RecordingQuality::Efficient).disabled(c.recording.gif),
            Item::new(localized("Original (até 4K)", "Original (up to 4K)", "Originale (jusqu’en 4K)"), 406).checked(!c.recording.gif && quality == RecordingQuality::Original).disabled(c.recording.gif),
            Item::new(localized("15 quadros/s", "15 fps", "15 images/s"), 412).checked(c.recording.fps == 15),
            Item::new(localized("30 quadros/s", "30 fps", "30 images/s"), 413).checked(c.recording.fps == 30 || (c.recording.gif && c.recording.fps == 60)),
            Item::new(localized("60 quadros/s", "60 fps", "60 images/s"), 414).checked(!c.recording.gif && c.recording.fps == 60).disabled(c.recording.gif),
            Item::sep(),
            Item::new("MP4", 415).checked(!c.recording.gif),
            Item::new(localized("GIF (até 720p, sem áudio)", "GIF (up to 720p, no audio)", "GIF (jusqu’à 720p, sans audio)"), 416).checked(c.recording.gif),
            Item::sep(),
            Item::new(localized("Pasta das gravações…", "Recording folder…", "Dossier des enregistrements…"), 404),
        ]
    } else {
        vec![
            Item::new(tr("Salvar em"), 0).disabled(true),
            Item::new(tr("Mesa"), 101).checked(c.dest == 0),
            Item::new(tr("Documentos"), 102).checked(c.dest == 1),
            Item::new(tr("Imagens › Capturas de Tela"), 104).checked(c.dest == 3),
            Item::new(tr("Área de Transferência"), 103).checked(c.dest == 2),
        ]
    };
    // a pasta escolhida em "Outro Local…" aparece com o nome dela, como no Mac
    let other = c.other.rsplit('\\').next().filter(|x| !x.is_empty()).map(|x| x.to_string()).unwrap_or(c.other.clone());
    if !ss().record && !other.is_empty() {
        items.push(Item::new(other, 106).checked(c.dest == 4));
    }
    if !ss().record {
        items.push(Item::new(tr("Outro Local…"), 105));
        let quality = localized("Qualidade JPEG", "JPEG Quality", "Qualité JPEG");
        let qualities = JPEG_PRESETS.iter().enumerate().map(|(index, &value)| {
            Item::new(format!("{value} %"), 542 + index as i32).checked(c.jpeg_quality == value)
        }).collect();
        items.push(Item::sep());
        items.push(Item::new(localized("Formato da imagem", "Image Format", "Format d’image"), 0).sub(vec![
            Item::new("PNG", 540).checked(c.image_format == ImageFormat::Png),
            Item::new("JPEG", 541).checked(c.image_format == ImageFormat::Jpeg),
            Item::sep(),
            Item::new(format!("{quality} · {} %", c.jpeg_quality), 0).sub(qualities).disabled(c.image_format != ImageFormat::Jpeg),
        ]));
        if ss().mode == Mode::Window {
            let padding = [0, 24, 48, 80].into_iter().enumerate().map(|(index, px)| {
                Item::new(format!("{px} px"), 554 + index as i32).checked(c.window_padding == px)
            }).collect();
            items.push(Item::new(localized("Aparência da janela", "Window Appearance", "Apparence de la fenêtre"), 0).sub(vec![
                Item::new(localized("Sombra da janela", "Window Shadow", "Ombre de la fenêtre"), 550).checked(c.window_shadow),
                Item::sep(),
                Item::new(localized("Fundo transparente", "Transparent Background", "Fond transparent"), 551).checked(c.window_background == 0),
                Item::new(localized("Fundo branco", "White Background", "Fond blanc"), 552).checked(c.window_background == 1),
                Item::new(localized("Fundo escuro", "Dark Background", "Fond sombre"), 553).checked(c.window_background == 2),
                Item::new(localized("Margem", "Padding", "Marge"), 0).sub(padding),
            ]));
        }
    }
    items.extend(c.preferences.menus(ss().mode == Mode::Region, ss().record));
    items.extend([
        Item::sep(),
        Item::new(tr("Temporizador"), 0).disabled(true),
        Item::new(tr("Nenhum"), 201).checked(c.timer == 0),
        Item::new(tr("5 Segundos"), 202).checked(c.timer == 5),
        Item::new(tr("10 Segundos"), 203).checked(c.timer == 10),
    ]);
    if !ss().record {
        items.extend([
            Item::sep(),
            Item::new(tr("Opções"), 0).disabled(true),
            Item::new(tr("Mostrar Miniatura Flutuante"), 301).checked(c.thumb),
            Item::new(tr("Lembrar Última Seleção"), 302).checked(c.remember),
            Item::new(tr("Mostrar Ponteiro do Mouse"), 303).checked(c.pointer),
            Item::new(tr("Copiar Também para a Área de Transferência"), 304).checked(c.copiar),
        ]);
    }
    items.extend([
        Item::sep(),
        Item::new(localized("Captura de rolagem vertical…", "Vertical scrolling capture…", "Capture défilante verticale…"), 520),
        Item::new(localized("Captura de rolagem horizontal…", "Horizontal scrolling capture…", "Capture défilante horizontale…"), 521),
        Item::new(localized("Copiar texto de uma área…", "Copy text from an area…", "Copier le texte d’une zone…"), 522),
        Item::new(localized("Ler código QR de uma área…", "Scan QR from an area…", "Lire un code QR dans une zone…"), 523),
        Item::sep(),
        Item::new(localized("Histórico de Capturas", "Capture History", "Historique des captures"), 501),
        Item::new(localized("Atalhos de Teclado…", "Keyboard Shortcuts…", "Raccourcis clavier…"), 502),
    ]);
    let o = &a().ov[ss().bar_ov];
    let oh = o.h;
    let p = POINT { x: ss().btn[B_OPTIONS].left, y: ss().btn[B_OPTIONS].top - (6.0 * o.m.sc) as i32 };
    unsafe {
        let _ = SetForegroundWindow(oh);
    }
    let mut id = ctxmenu::show_items(oh, p, &items);
    if !ss().on {
        return;
    }
    if matches!(id, 501 | 502) {
        end_session();
        if id == 501 { history::show(); } else { hotkey_ui::show(); }
        return;
    }
    if (520..=523).contains(&id) {
        end_session();
        start_session(SCROLL_VERTICAL + (id as i32 - 520), 0);
        return;
    }
    {
        let (mut selection, bounds) = (ss().sel, ss().shot.vr);
        let changed = if id == capture_preferences::CUSTOM_SIZE {
            let mut preferences = a().cfg.preferences;
            if let Some(rect) = preferences.custom_size(oh, selection, bounds) {
                a().cfg.preferences = preferences;
                selection = rect;
                true
            } else { false }
        } else {
            a().cfg.preferences.apply_menu(id, &mut selection, bounds)
        };
        if changed && ss().on {
            ss().sel = selection;
            save_cfg(false);
            ss().hot = -1;
            ss().press = -1;
            invalidate_all();
            return;
        }
    }
    let cfg = &mut a().cfg;
    match id {
        540 => cfg.image_format = ImageFormat::Png,
        541 => cfg.image_format = ImageFormat::Jpeg,
        542..=548 => cfg.jpeg_quality = JPEG_PRESETS[(id - 542) as usize],
        550 => cfg.window_shadow = !cfg.window_shadow,
        551..=553 => cfg.window_background = (id - 551) as u8,
        554..=557 => cfg.window_padding = [0, 24, 48, 80][(id - 554) as usize],
        101 => cfg.dest = 0,
        102 => cfg.dest = 1,
        103 => cfg.dest = 2,
        104 => cfg.dest = 3,
        106 => cfg.dest = 4,
        105 => {
            if pick_other_folder(oh) {
                a().cfg.dest = 4;
            } else {
                id = 0;
            }
        }
        201 => cfg.timer = 0,
        202 => cfg.timer = 5,
        203 => cfg.timer = 10,
        301 => cfg.thumb = !cfg.thumb,
        302 => cfg.remember = !cfg.remember,
        303 => cfg.pointer = !cfg.pointer,
        304 => cfg.copiar = !cfg.copiar,
        401 => cfg.recording.audio = RecordingAudio::Off,
        402 => cfg.recording.audio = RecordingAudio::Microphone,
        403 => cfg.recording.audio = RecordingAudio::System,
        404 => {
            let current = capture_destination::capture_folder(CaptureKind::Recording).ok();
            if let Some(folder) = capture_destination::pick_folder(oh, current.as_deref()) {
                match capture_destination::validate_folder(&folder) {
                    Ok(()) => app2d::set_app_setting(capture_destination::VIDEO_FOLDER_SETTING, &folder.to_string_lossy()),
                    Err(error) => recording_error(&error.to_string()),
                }
            }
        }
        405 => cfg.recording.quality = RecordingQuality::Efficient,
        406 => cfg.recording.quality = RecordingQuality::Original,
        407 => cfg.recording.audio = RecordingAudio::MicrophoneAndSystem,
        408 => cfg.recording.pointer = !cfg.recording.pointer,
        409 => cfg.recording.camera = !cfg.recording.camera,
        410 => cfg.recording.keys = !cfg.recording.keys,
        411 => cfg.recording.presentation = !cfg.recording.presentation,
        412 => cfg.recording.fps = 15,
        413 => cfg.recording.fps = 30,
        414 => cfg.recording.fps = 60,
        415 => cfg.recording.gif = false,
        416 => cfg.recording.gif = true,
        417 => match recording::camera_recording::choices() {
            Ok(devices) if !devices.is_empty() => {
                let mut cameras = vec![Item::new(localized("Automática", "Automatic", "Automatique"), 1).checked(cfg.recording.camera_id == 0)];
                for (i, (camera_id, name)) in devices.iter().enumerate() {
                    cameras.push(Item::new(name, i as i32 + 2).checked(cfg.recording.camera_id == *camera_id));
                }
                match ctxmenu::show_items(oh, p, &cameras) {
                    0 => (),
                    1 => cfg.recording.camera_id = 0,
                    selected => if let Some((id, _)) = devices.get((selected - 2) as usize) { cfg.recording.camera_id = *id; },
                }
            }
            Ok(_) => recording_error(&localized("Nenhuma câmera compatível foi encontrada.", "No compatible camera is available.", "Aucune caméra compatible n’est disponible.")),
            Err(error) => recording_error(&error),
        },
        _ => {}
    }
    if matches!(id, 101..=106 | 201..=203 | 301..=304 | 401..=403 | 405..=417 | 540..=548 | 550..=557) {
        save_cfg(matches!(id, 101..=106));
    }
    ss().hot = -1;
    ss().press = -1;
    invalidate_all();
}
fn bar_click(b: usize) {
    let s = ss();
    match b {
        B_CLOSE => cancel_session(),
        B_SCREEN | B_RSCREEN => {
            s.mode = Mode::Screen;
            s.record = b == B_RSCREEN;
        }
        B_WINDOW | B_RWINDOW => {
            s.mode = Mode::Window;
            s.record = b == B_RWINDOW;
            s.hover = window_at(s.cur);
        }
        B_REGION | B_RREGION => {
            s.mode = Mode::Region;
            s.record = b == B_RREGION;
            if !s.has_sel {
                s.sel = default_sel();
                s.has_sel = true;
            }
        }
        B_OPTIONS => show_options(),
        B_CAPTURE if btn_enabled(b) => capture_now(),
        _ => {}
    }
    invalidate_all();
}
fn start_session(kind: i32, flags: isize) {
    if ss().on || scroll_capture::active() {
        return;
    }
    history::close_quick();
    a().cfg = load_cfg();
    let clip = flags & FLAG_CLIPBOARD != 0;
    let force_file = flags & FLAG_FILE != 0;
    let direct = flags & FLAG_DIRECT != 0;
    let prior = a().thumb.as_ref().map(|thumb| (thumb.path.clone(), thumb.video));
    destroy_thumb();
    if prior.is_some() {
        unsafe {
            let _ = DwmFlush(); // a miniatura não pode sair na foto
        }
    }
    if kind == 3 {
        let mut sh = Shot::default();
        if !snap(&mut sh) {
            return;
        }
        let mon = if force_file || flags & FLAG_MONITOR != 0 { mon_index_at(&monitors(), sh.cur_pt).map(|i| i as i32).unwrap_or(-1) } else { -1 };
        run(Job { kind: JobKind::Screens, mon, clip: clip || (!force_file && a().cfg.dest == 2), ..Default::default() }, Some(&sh));
        return;
    }
    if kind == RECORD_SCREEN && direct {
        let mut cursor = POINT::default();
        unsafe { let _ = GetCursorPos(&mut cursor); }
        let mons = monitors();
        if let Some(monitor) = mon_index_at(&mons, cursor).and_then(|i| mons.get(i)) {
            let job = Job { kind: JobKind::Recording, r: monitor.rc, recording: a().cfg.recording, ..Default::default() };
            if a().cfg.timer > 0 {
                start_countdown(job, a().cfg.timer);
            } else {
                run(job, None);
            }
        }
        return;
    }
    a().s = Sess::default();
    let s = ss();
    s.mons = monitors();
    if s.mons.is_empty() {
        return;
    }
    if !snap(&mut s.shot) {
        return;
    }
    s.on = true;
    s.suppressed_thumb = prior;
    s.bar = kind == 5 || (!direct && matches!(kind, RECORD_SCREEN | RECORD_WINDOW | RECORD_REGION));
    s.clip = clip;
    s.force_file = force_file;
    s.record = matches!(kind, RECORD_SCREEN | RECORD_WINDOW | RECORD_REGION);
    s.special = matches!(kind, SCROLL_VERTICAL | SCROLL_HORIZONTAL | EXTRACT_TEXT | SCAN_QR).then_some(kind);
    s.wins = list_windows();
    unsafe {
        let _ = GetCursorPos(&mut s.cur);
    }
    s.last = s.cur;
    s.mode = match kind {
        5 => [Mode::Screen, Mode::Window, Mode::Region][a().cfg.mode as usize],
        CAPTURE_WINDOW | RECORD_WINDOW => Mode::Window,
        RECORD_SCREEN => Mode::Screen,
        _ => Mode::Region,
    };
    if s.bar {
        let c = &a().cfg;
        let vr = s.shot.vr;
        let dentro = c.sel.left >= vr.left && c.sel.top >= vr.top && c.sel.right <= vr.right && c.sel.bottom <= vr.bottom;
        s.sel = if c.remember && c.has_sel && dentro { c.sel } else { default_sel() };
        s.has_sel = true;
    }
    ensure_cursors();
    let mons = s.mons.clone();
    ensure_overlays(&mons);
    for o in a().ov.iter_mut() {
        upload(o);
    }
    if s.bar {
        s.bar_ov = mon_index_at(&mons, s.cur).unwrap_or_else(|| a().ov.iter().position(|o| o.m.primary).unwrap_or(0));
        let m = a().ov[s.bar_ov].m;
        layout_bar(&m);
    }
    s.hover = if s.mode == Mode::Window { window_at(s.cur) } else { -1 };
    unsafe {
        let hi: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        s.kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), hi, 0).unwrap_or_default();
        // escondidas (cloak) enquanto o primeiro quadro é desenhado: a tela não pisca
        for o in &a().ov {
            let c = BOOL(1);
            let _ = DwmSetWindowAttribute(o.h, DWMWA_CLOAK, &c as *const _ as *const c_void, 4);
            let _ = SetWindowPos(o.h, HWND_TOPMOST, o.m.rc.left, o.m.rc.top, o.m.rc.right - o.m.rc.left, o.m.rc.bottom - o.m.rc.top, SWP_SHOWWINDOW | SWP_NOACTIVATE);
        }
        for i in 0..a().ov.len() {
            render(i);
            let _ = ValidateRect(a().ov[i].h, None);
        }
        for o in &a().ov {
            let c = BOOL(0);
            let _ = DwmSetWindowAttribute(o.h, DWMWA_CLOAK, &c as *const _ as *const c_void, 4);
        }
        let mi = mon_index_at(&s.mons, s.cur).filter(|&i| i < a().ov.len()).unwrap_or(0);
        let _ = SetForegroundWindow(a().ov[mi].h);
        SetCursor(cursor_now());
    }
}
fn on_move(p: POINT) {
    let s = ss();
    let d = POINT { x: p.x - s.last.x, y: p.y - s.last.y };
    s.cur = p;
    match s.drag {
        Drag::New => {
            if s.space {
                s.p0.x += d.x; // Espaço seguro: move a seleção
                s.p0.y += d.y;
            }
            if (s.cur.x - s.p0.x).abs() > 2 || (s.cur.y - s.p0.y).abs() > 2 {
                s.moved = true;
            }
        }
        Drag::Move => {
            let mut r = offset(s.sel0, p.x - s.p0.x, p.y - s.p0.y);
            let v = s.shot.vr;
            if r.left < v.left {
                r = offset(r, v.left - r.left, 0);
            }
            if r.top < v.top {
                r = offset(r, 0, v.top - r.top);
            }
            if r.right > v.right {
                r = offset(r, v.right - r.right, 0);
            }
            if r.bottom > v.bottom {
                r = offset(r, 0, v.bottom - r.bottom);
            }
            s.sel = r;
        }
        Drag::Size => {
            let mut r = s.sel0;
            let (dx, dy, h) = (p.x - s.p0.x, p.y - s.p0.y, s.handle);
            if matches!(h, 0 | 6 | 7) {
                r.left += dx;
            }
            if matches!(h, 2..=4) {
                r.right += dx;
            }
            if matches!(h, 0..=2) {
                r.top += dy;
            }
            if matches!(h, 4..=6) {
                r.bottom += dy;
            }
            let resized = norm(POINT { x: r.left, y: r.top }, POINT { x: r.right, y: r.bottom });
            s.sel = a().cfg.preferences.resize(resized, h, s.shot.vr);
        }
        _ => {}
    }
    s.last = p;
    if s.bar && matches!(s.drag, Drag::None | Drag::Bar) {
        let b = bar_hit(p);
        s.hot = if b >= 0 && btn_enabled(b as usize) { b } else { -1 };
    }
    if s.mode == Mode::Window && s.drag != Drag::Bar {
        s.hover = if bar_hit(p) == -1 { window_at(p) } else { -1 };
    }
    invalidate_all();
}
fn on_down(h: HWND, p: POINT) {
    let s = ss();
    s.cur = p;
    s.last = p;
    unsafe {
        SetCapture(h);
    }
    let b = bar_hit(p);
    if b != -1 {
        s.drag = Drag::Bar;
        s.press = b;
        invalidate_all();
        return;
    }
    s.moved = false;
    if s.mode == Mode::Region {
        let hh = handle_hit(p);
        if hh >= 0 {
            (s.drag, s.handle, s.sel0, s.p0) = (Drag::Size, hh, s.sel, p);
        } else if s.bar && s.has_sel && in_rc(&s.sel, p) {
            (s.drag, s.sel0, s.p0) = (Drag::Move, s.sel, p);
        } else {
            (s.drag, s.p0) = (Drag::New, p);
        }
    } else {
        s.drag = Drag::Click;
    }
    invalidate_all();
}
fn on_up(p: POINT) {
    let s = ss();
    s.cur = p;
    let d = s.drag;
    s.drag = Drag::None;
    unsafe {
        if !GetCapture().0.is_null() {
            let _ = ReleaseCapture();
        }
    }
    match d {
        Drag::Bar => {
            let b = s.press;
            s.press = -1;
            if b >= 0 && bar_hit(p) == b && btn_enabled(b as usize) {
                bar_click(b as usize);
            }
            invalidate_all();
            return;
        }
        Drag::New => {
            s.drag = Drag::New; // para sel_now ver a seleção do arraste
            let r = sel_now();
            s.drag = Drag::None;
            let big = s.moved && r.right - r.left >= 3 && r.bottom - r.top >= 3;
            if s.bar {
                if big {
                    s.sel = r;
                }
            } else if big {
                launch(Job { kind: JobKind::Region, r, ..Default::default() });
                return;
            }
        }
        Drag::Click => {
            if s.mode == Mode::Window {
                let i = window_at(p);
                if i >= 0 {
                    let w_ = s.wins[i as usize];
                    launch(Job { kind: JobKind::Window, w: w_.h, process: w_.pid, r: w_.r, shadow: !s.alt, ..Default::default() });
                    return;
                }
            } else if s.mode == Mode::Screen {
                if let Some(m) = mon_index_at(&s.mons, p) {
                    launch(Job { kind: JobKind::Screens, mon: m as i32, r: s.mons[m].rc, ..Default::default() });
                    return;
                }
            }
        }
        _ => {}
    }
    invalidate_all();
}
fn on_key(vk: u16, down: bool) {
    let s = ss();
    if !s.on {
        return;
    }
    if vk == VK_ESCAPE.0 && down {
        if s.drag == Drag::New && s.bar {
            s.drag = Drag::None;
            unsafe {
                let _ = ReleaseCapture();
            }
            invalidate_all();
            return;
        }
        cancel_session();
        return;
    }
    if vk == VK_SPACE.0 {
        if down && !s.space {
            if s.drag == Drag::New {
                s.space = true;
            } else if !s.bar && s.drag == Drag::None {
                // Cmd+Shift+4 e Espaço: alterna a mira e a câmera de janela
                s.mode = if s.mode == Mode::Window { Mode::Region } else { Mode::Window };
                unsafe {
                    let _ = GetCursorPos(&mut s.cur);
                }
                s.hover = if s.mode == Mode::Window { window_at(s.cur) } else { -1 };
                unsafe {
                    SetCursor(cursor_now());
                }
                invalidate_all();
            }
            s.space = true;
        } else if !down {
            s.space = false;
        }
        return;
    }
    if vk == VK_RETURN.0 && down && s.bar && s.drag == Drag::None {
        capture_now();
        return;
    }
    if vk == VK_MENU.0 {
        invalidate_all();
    }
}
extern "system" fn ov_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if A.get().is_none() {
            return DefWindowProcW(h, m, w_, l);
        }
        let vp = || {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            p
        };
        let on = ss().on;
        match m {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(h, &mut ps);
                if let Some(i) = a().ov.iter().position(|o| o.h == h) {
                    render(i);
                }
                let _ = EndPaint(h, &ps);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_SETCURSOR if on => {
                SetCursor(cursor_now());
                return LRESULT(1);
            }
            WM_MOUSEMOVE if on => on_move(vp()),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if on => on_down(h, vp()),
            WM_LBUTTONUP if on => on_up(vp()),
            WM_RBUTTONUP | WM_DPICHANGED => {}
            WM_CAPTURECHANGED => {
                if on && ss().drag != Drag::None && HWND(l.0 as *mut c_void) != h {
                    ss().drag = Drag::None;
                    invalidate_all();
                }
            }
            WM_CLOSE => {
                if on {
                    end_session();
                }
            }
            _ => return DefWindowProcW(h, m, w_, l),
        }
        LRESULT(0)
    }
}

// ---------------------------------------------------------------- contagem regressiva (Temporizador)
fn paint_count() {
    let Some(c) = a().count.as_mut() else { return };
    let Some(rt) = c.l.rt.clone() else { return };
    unsafe {
        let rtb: ID2D1RenderTarget = rt.cast().unwrap();
        let Ok(br) = rt.CreateSolidColorBrush(&col(0.0, 0.0, 0.0, 1.0), None) else { return };
        rt.BeginDraw();
        rt.Clear(Some(&col(0.0, 0.0, 0.0, 0.0)));
        let wd = c.l.w as f32;
        br.SetColor(&col(0.1, 0.1, 0.11, 0.72));
        rt.FillRoundedRectangle(&rr(rf(0.0, 0.0, wd, wd), 22.0 * c.sc, 22.0 * c.sc), &br);
        let f = fmt(54.0 * c.sc, DWRITE_FONT_WEIGHT_SEMI_BOLD);
        let recording = c.j.kind == JobKind::Recording;
        text(&rtb, &br, &c.left.to_string(), &f, rf(0.0, 0.0, wd, wd - if recording { 18.0 * c.sc } else { 0.0 }), col(1.0, 1.0, 1.0, 0.95), DWRITE_TEXT_ALIGNMENT_CENTER);
        if recording {
            let f = fmt(13.0 * c.sc, DWRITE_FONT_WEIGHT_MEDIUM);
            text(&rtb, &br, &localized("Cancelar", "Cancel", "Annuler"), &f, rf(0.0, wd - 31.0 * c.sc, wd, wd), col(1.0, 1.0, 1.0, 0.9), DWRITE_TEXT_ALIGNMENT_CENTER);
        }
        let _ = rt.EndDraw(None, None);
    }
    c.l.show(c.pos, 255);
}
extern "system" fn count_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_LBUTTONUP if a().count.as_ref().is_some_and(|c| c.j.kind == JobKind::Recording) => {
                cancel_countdown();
                LRESULT(0)
            }
            _ => DefWindowProcW(h, m, w_, l),
        }
    }
}
fn start_countdown(j: Job, secs: i32) {
    let ms = monitors();
    let todas = j.kind == JobKind::Screens && j.mon < 0;
    let mut ctr = if todas { POINT::default() } else { center(&j.r) };
    let Some(mi) = mon_index_at(&ms, ctr) else { return };
    if todas {
        ctr = center(&ms[mi].rc);
    }
    let sc = ms[mi].sc;
    let n = (110.0 * sc).round() as i32;
    let mut c = Box::new(Count { l: Layer::default(), j, left: secs, sc, pos: POINT { x: ctr.x - n / 2, y: ctr.y - n / 2 } });
    let style = if j.kind == JobKind::Recording { WS_EX_NOACTIVATE } else { WS_EX_TRANSPARENT | WS_EX_NOACTIVATE };
    if !c.l.create(w!("SequoiaCapturaContagem"), Some(count_proc), n, n, style) {
        c.l.destroy();
        return;
    }
    a().count = Some(c);
    paint_count();
    unsafe {
        SetTimer(a().msg, T_COUNT, 1000, None);
    }
}
fn cancel_countdown() {
    if let Some(mut c) = a().count.take() {
        unsafe { let _ = KillTimer(a().msg, T_COUNT); }
        c.l.destroy();
    }
}
fn tick_count() {
    let j = unsafe {
        let Some(c) = a().count.as_mut() else {
            let _ = KillTimer(a().msg, T_COUNT);
            return;
        };
        c.left -= 1;
        if c.left > 0 {
            paint_count();
            return;
        }
        let _ = KillTimer(a().msg, T_COUNT);
        let mut c = a().count.take().unwrap();
        c.l.destroy();
        let _ = DwmFlush();
        c.j
    };
    run(j, None); // foto nova: o temporizador existe para pegar a tela de agora
}

// ---------------------------------------------------------------- gravação
#[derive(Clone, Copy, PartialEq)]
enum RecordingState {
    Recording,
    Saving,
    Cancelling,
}

struct ActiveRecording {
    encoder: recording::Recording,
    path: PathBuf,
    started: Instant,
    paused_at: Option<Instant>,
    pause_time: Duration,
    monitor: Mon,
    badge: Layer,
    state: RecordingState,
    retake: i32,
    presentation: bool,
    shows_keys: bool,
}

impl ActiveRecording {
    fn seconds(&self) -> u64 {
        self.paused_at.unwrap_or_else(Instant::now).duration_since(self.started).saturating_sub(self.pause_time).as_secs()
    }
}

fn recording_status(flags: usize, seconds: u64, wait: bool) {
    if let Some(window) = find_window("ShellMensagens") {
        let payload = LPARAM(seconds.min(isize::MAX as u64) as isize);
        unsafe {
            if wait {
                let _ = SendMessageTimeoutW(window, reg_msg("ShellGravacaoVideo"), WPARAM(flags), payload, SMTO_ABORTIFHUNG, 350, None);
            } else {
                let _ = PostMessageW(window, reg_msg("ShellGravacaoVideo"), WPARAM(flags), payload);
            }
        }
    }
}

fn capture_error(message: &str, detail: &str) {
    unsafe {
        let title = wz(&tr("Captura de Tela"));
        let message = wz(&format!("{message}\r\n\r\n{detail}"));
        MessageBoxW(None, pc(&message), pc(&title), MB_OK | MB_ICONERROR);
    }
}

fn recording_error(detail: &str) {
    capture_error(&localized("Não foi possível gravar a tela.", "Couldn’t record the screen.", "Impossible d’enregistrer l’écran."), detail);
}

fn paint_recording() {
    let Some(r) = a().recording.as_ref() else { return };
    let Some(rt) = r.badge.rt.as_ref() else { return };
    let (sc, w, h) = (r.monitor.sc, r.badge.w as f32, r.badge.hh as f32);
    let (pause, stop, cancel) = (w - 250.0 * sc, w - 150.0 * sc, w - 76.0 * sc);
    let elapsed = r.seconds();
    let is_paused = r.paused_at.is_some();
    recording_status(1 | (usize::from(is_paused) << 1) | (usize::from(r.presentation) << 2), elapsed, false);
    let label = match r.state {
        RecordingState::Recording => format!("{:02}:{:02}:{:02}", elapsed / 3600, elapsed / 60 % 60, elapsed % 60),
        RecordingState::Saving => localized("Salvando…", "Saving…", "Enregistrement…"),
        RecordingState::Cancelling => localized("Cancelando…", "Cancelling…", "Annulation…"),
    };
    unsafe {
        let Ok(draw) = rt.cast::<ID2D1RenderTarget>() else { return };
        let Ok(br) = rt.CreateSolidColorBrush(&col(0.13, 0.13, 0.15, 0.98), None) else { return };
        let font = fmt(13.0 * sc, DWRITE_FONT_WEIGHT_MEDIUM);
        rt.BeginDraw();
        rt.Clear(Some(&col(0.0, 0.0, 0.0, 0.0)));
        rt.FillRoundedRectangle(&rr(rf(0.0, 0.0, w, h), 12.0 * sc, 12.0 * sc), &br);
        let white = col(0.97, 0.97, 0.98, 1.0);
        if r.state == RecordingState::Recording {
            br.SetColor(&if is_paused { col(1.0, 0.70, 0.26, 1.0) } else { col(1.0, 0.27, 0.31, 1.0) });
            rt.FillEllipse(&ell(pt(17.0 * sc, h / 2.0), 4.5 * sc, 4.5 * sc), &br);
            text(&draw, &br, &label, &font, rf(30.0 * sc, 0.0, pause, h), white, LEAD);
            if r.shows_keys {
                let keys = localized("Teclas", "Keys", "Clavier");
                text(&draw, &br, &keys, &font, rf(101.0 * sc, 0.0, pause, h), white, LEAD);
            }
            for (x1, x2, caption, fill) in [
                (pause, stop - 3.0 * sc, if is_paused { localized("Retomar", "Resume", "Reprendre") } else { localized("Pausar", "Pause", "Pause") }, col(1.0, 1.0, 1.0, 0.13)),
                (stop, cancel - 3.0 * sc, localized("Parar", "Stop", "Arrêter"), col(0.78, 0.15, 0.21, 1.0)),
                (cancel, w - 6.0 * sc, localized("Cancelar", "Cancel", "Annuler"), col(1.0, 1.0, 1.0, 0.13)),
            ] {
                let area = rf(x1, 5.0 * sc, x2, h - 5.0 * sc);
                br.SetColor(&fill);
                rt.FillRoundedRectangle(&rr(area, 7.0 * sc, 7.0 * sc), &br);
                text(&draw, &br, &caption, &font, area, white, DWRITE_TEXT_ALIGNMENT_CENTER);
            }
        } else {
            text(&draw, &br, &label, &font, rf(0.0, 0.0, w, h), white, DWRITE_TEXT_ALIGNMENT_CENTER);
        }
        let _ = rt.EndDraw(None, None);
        let mut rwin = RECT::default();
        if GetWindowRect(r.badge.h, &mut rwin).is_ok() {
            r.badge.show(POINT { x: rwin.left, y: rwin.top }, 255);
        }
    }
}

fn finish_recording(cancel: bool) {
    let Some(r) = a().recording.as_mut() else { return };
    if r.state != RecordingState::Recording {
        return;
    }
    if cancel {
        r.state = RecordingState::Cancelling;
        r.encoder.cancel();
    } else {
        r.state = RecordingState::Saving;
        r.encoder.stop();
    }
    paint_recording();
}

fn pause_recording(pause: bool) {
    let Some(r) = a().recording.as_mut() else { return };
    if r.state != RecordingState::Recording || r.paused_at.is_some() == pause {
        return;
    }
    if pause {
        r.paused_at = Some(Instant::now());
    } else if let Some(started) = r.paused_at.take() {
        r.pause_time += started.elapsed();
    }
    r.encoder.pause(pause);
    paint_recording();
}

extern "system" fn recording_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_LBUTTONUP => {
                if let Some(r) = a().recording.as_ref() {
                    let x = get_x_lparam(l) as f32;
                    let w = r.badge.w as f32;
                    let y = get_y_lparam(l) as f32;
                    if x >= w - 250.0 * r.monitor.sc && y >= 5.0 * r.monitor.sc && y <= r.badge.hh as f32 - 5.0 * r.monitor.sc {
                        if x < w - 150.0 * r.monitor.sc {
                            pause_recording(r.paused_at.is_none());
                        } else {
                            finish_recording(x >= w - 76.0 * r.monitor.sc);
                        }
                    }
                }
            }
            WM_CLOSE => finish_recording(false),
            _ => return DefWindowProcW(h, m, w_, l),
        }
    }
    LRESULT(0)
}

fn start_recording(mut rect: RECT, window: HWND, process: u32, options: RecordingOptions) {
    let source = if window.is_invalid() {
        Source::Screen(rect)
    } else {
        let mut current_process = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut current_process)); }
        if current_process != process || unsafe { IsIconic(window).as_bool() } {
            recording_error(&localized("A janela selecionada não está mais disponível.", "The selected window is no longer available.", "La fenêtre sélectionnée n’est plus disponible."));
            return;
        }
        rect = efb_of(window);
        Source::Window { handle: window.0 as isize, process, bounds: rect }
    };
    if a().recording.is_some() {
        return;
    }
    let mons = monitors();
    let Some(mon) = mon_index_at(&mons, center(&rect)).or_else(|| mons.iter().position(|m| m.primary)) else { return };
    let monitor = mons[mon];
    let path = if options.gif { capture_destination::unique_animation_path() } else { capture_destination::unique_capture_path(CaptureKind::Recording) };
    let path = match path {
        Ok(path) => path,
        Err(error) => {
            recording_error(&error.to_string());
            return;
        }
    };
    let width = if options.keys { 405.0 } else { 350.0 };
    let (w, h) = ((width * monitor.sc).round() as i32, (42.0 * monitor.sc).round() as i32);
    let mut badge = Layer::default();
    if !badge.create(w!("WacOSIndicadorGravacao"), Some(recording_proc), w, h, WS_EX_NOACTIVATE) {
        badge.destroy();
        let _ = std::fs::remove_file(path);
        recording_error(&localized("Controle de gravação indisponível.", "Recording controls are unavailable.", "Les commandes d’enregistrement sont indisponibles."));
        return;
    }
    unsafe {
        let _ = SetWindowDisplayAffinity(badge.h, WDA_EXCLUDEFROMCAPTURE);
        let y = monitor.work.top.max(monitor.rc.top + (34.0 * monitor.sc) as i32);
        let _ = SetWindowPos(badge.h, HWND_TOPMOST, monitor.work.right - w - (16.0 * monitor.sc) as i32,
            y + (12.0 * monitor.sc) as i32, w, h, SWP_NOACTIVATE);
        let _ = DwmFlush();
    }
    if options.presentation {
        recording_status(5, 0, true);
        unsafe { let _ = DwmFlush(); }
    }
    let encoder = match recording::Recording::start_with_options(source, path.clone(), options) {
        Ok(encoder) => encoder,
        Err(error) => {
            recording_status(0, 0, false);
            badge.destroy();
            let _ = std::fs::remove_file(path);
            recording_error(&error);
            return;
        }
    };
    let retake = if !window.is_invalid() { RECORD_WINDOW } else if rect == monitor.rc { RECORD_SCREEN } else { RECORD_REGION };
    a().recording = Some(ActiveRecording {
        encoder, path, started: Instant::now(), paused_at: None, pause_time: Duration::ZERO, monitor, badge,
        state: RecordingState::Recording, retake, presentation: options.presentation, shows_keys: options.keys,
    });
    paint_recording();
    unsafe { SetTimer(a().msg, T_RECORDING, 200, None) };
}

fn tick_recording() {
    let Some(r) = a().recording.as_mut() else { return };
    let Some(result) = r.encoder.result() else {
        paint_recording();
        return;
    };
    unsafe { let _ = KillTimer(a().msg, T_RECORDING); }
    let mut r = a().recording.take().unwrap();
    r.badge.destroy();
    recording_status(0, 0, false);
    if r.state != RecordingState::Cancelling && result.is_ok() {
        history::remember(&r.path);
    }
    if a().exit_after_recording {
        unsafe { PostQuitMessage(0); }
        return;
    }
    if r.state == RecordingState::Cancelling {
        return;
    }
    match result {
        Ok(()) => {
            let path = r.path.to_string_lossy();
            let p = wz(&path);
            unsafe { SHChangeNotify(SHCNE_CREATE, SHCNF_PATHW | SHCNF_FLUSHNOWAIT, Some(p.as_ptr().cast()), None) };
            let poster = r.encoder.poster().map(|(w, h, px)| Img { w, h, px, alpha: false }).unwrap_or_else(|| {
                Img { w: 230, h: 130, px: [36, 34, 33, 255].repeat(230 * 130), alpha: false }
            });
            show_preview(&poster, &path, &r.monitor, r.retake);
        }
        Err(detail) => recording_error(&detail),
    }
}

// ---------------------------------------------------------------- miniatura flutuante
fn destroy_thumb() {
    if let Some(mut t) = a().thumb.take() {
        t.l.destroy();
    }
}
fn thumb_out() {
    if let Some(t) = a().thumb.as_mut() {
        if t.phase != 2 {
            t.phase = 2;
            t.t0 = now_ms();
            t.out_from = t.off;
        }
    }
}
fn thumb_place() {
    if let Some(t) = a().thumb.as_ref() {
        t.l.show(POINT { x: t.home.x + t.off.round() as i32, y: t.home.y }, t.alpha);
    }
}
fn thumb_tick() {
    let Some(t) = a().thumb.as_mut() else { return };
    let now = now_ms();
    if t.dragging {
        return;
    }
    if t.phase == 0 {
        let k = ((now - t.t0) / 300.0).min(1.0) as f32;
        let e = 1.0 - (1.0 - k).powi(3);
        t.off = (1.0 - e) * 70.0 * t.sc * t.side;
        t.alpha = (255.0 * (k * 1.6).min(1.0)).round() as u8;
        if k >= 1.0 {
            t.phase = 1;
            t.stay_until = now + t.duration;
        }
    } else if t.phase == 1 {
        t.alpha = 255;
        if !t.swipe {
            t.off = 0.0;
        }
        if !t.hover && !t.down && now > t.stay_until {
            thumb_out();
        }
    }
    let t = a().thumb.as_mut().unwrap();
    if t.phase == 2 {
        let k = ((now - t.t0) / 260.0).min(1.0) as f32;
        t.off = t.out_from + k * k * (t.l.w as f32 + 60.0 * t.sc) * t.side;
        t.alpha = (255.0 * (1.0 - k)).round() as u8;
        if k >= 1.0 {
            destroy_thumb();
            return;
        }
    }
    thumb_place();
}
fn thumb_menu(h: HWND) {
    use ctxmenu::Item;
    let video = a().thumb.as_ref().is_some_and(|t| t.video);
    let animated = a().thumb.as_ref().is_some_and(|t| t.path.to_ascii_lowercase().ends_with(".gif"));
    let open_label = if video { localized("Editar Vídeo", "Edit Video", "Modifier la vidéo") }
        else if animated { localized("Reproduzir GIF", "Play GIF", "Lire le GIF") }
        else { localized("Editar Captura", "Edit Screenshot", "Modifier la capture") };
    let mut items = vec![Item::new(open_label, 1)];
    if !video && !animated {
        items.push(Item::new(tr("Copiar"), 4));
        items.push(Item::new(localized("Fixar imagem na tela", "Pin Image on Screen", "Épingler l’image à l’écran"), 10));
    } else if video {
        items.push(Item::new(localized("Reproduzir original", "Play original", "Lire l’original"), 9));
    }
    items.extend([
        Item::new(tr("Mostrar no Finder"), 3),
        Item::new(localized("Informações do arquivo", "File Information", "Informations sur le fichier"), 11),
        Item::new(localized("Refazer", "Retake", "Reprendre"), 7).disabled(a().thumb.as_ref().is_none_or(|t| t.retake == 0)),
        Item::sep(),
        Item::new(tr("Apagar"), 5),
        Item::new(tr("Fechar"), 6),
        Item::sep(),
        Item::new(localized("Histórico de Capturas", "Capture History", "Historique des captures"), 8),
    ]);
    {
        let t = a().thumb.as_mut().unwrap();
        t.down = false;
        t.hover = true;
    }
    unsafe {
        // a miniatura não ativa: Alt com uma tecla sem uso no meio (vkE8) libera a frente sem o app de trás abrir o menu dele
        let m = 0x53484C4Cusize;
        keybd_event(VK_MENU.0 as u8, 0, KEYBD_EVENT_FLAGS(0), m);
        keybd_event(0xE8, 0, KEYBD_EVENT_FLAGS(0), m);
        keybd_event(0xE8, 0, KEYEVENTF_KEYUP, m);
        keybd_event(VK_MENU.0 as u8, 0, KEYEVENTF_KEYUP, m);
        let _ = SetForegroundWindow(h);
    }
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    let id = ctxmenu::show_items(h, p, &items);
    thumb_action(h, id);
}

fn queue_thumbnail_copy(path: String) -> std::result::Result<(), String> {
    if a().thumbnail_copies.is_none() {
        let copies = clipboard::ThumbnailCopies::start(a().msg).map_err(|error| error.to_string())?;
        a().thumbnail_copies = Some(copies);
    }
    if let Err(error) = a().thumbnail_copies.as_ref().unwrap().queue(path) {
        a().thumbnail_copies = None;
        return Err(error.to_string());
    }
    Ok(())
}

fn thumbnail_copy_error(path: &str, detail: &str) {
    capture_error(&localized("Não foi possível copiar a captura.", "Couldn’t copy the capture.", "Impossible de copier la capture."), &format!("{path}\r\n{detail}"));
}

fn recycle_capture(owner: HWND, path: &Path, video: bool) -> bool {
    let result = (|| -> Result<bool> {
        unsafe {
            let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            operation.SetOwnerWindow(owner)?;
            operation.SetOperationFlags(FOF_ALLOWUNDO | FOF_SILENT | FOFX_RECYCLEONDELETE)?;
            let mut paths = vec![path.to_path_buf()];
            if video {
                paths.extend([pointer_trace::path(path), recording::camera_recording::path(path)]
                    .into_iter().filter(|track| track.is_file()));
            }
            for path in paths {
                use std::os::windows::ffi::OsStrExt;
                let filename: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
                let item: IShellItem = SHCreateItemFromParsingName(pc(&filename), None)?;
                operation.DeleteItem(&item, None)?;
            }
            operation.PerformOperations()?;
            Ok(!operation.GetAnyOperationsAborted()?.as_bool())
        }
    })();
    match result {
        Ok(done) => done,
        Err(error) => {
            capture_error(&localized("Não foi possível mover a captura para a Lixeira.", "Couldn’t move the capture to the Recycle Bin.", "Impossible de déplacer la capture dans la Corbeille."), &error.to_string());
            false
        }
    }
}

fn thumb_action(h: HWND, id: i32) {
    let Some(thumb) = a().thumb.as_ref().filter(|t| t.phase != 2) else { return };
    let (path, retake, video) = (thumb.path.clone(), thumb.retake, thumb.video);
    match id {
        1 => {
            open_preview(&path, video);
            destroy_thumb();
        }
        10 => {
            destroy_thumb();
            pinned_image::show(std::path::Path::new(&path));
        }
        11 => capture_properties(h, std::path::Path::new(&path)),
        3 => {
            let p = wz(&path);
            unsafe {
                let mut item = std::ptr::null_mut();
                if SHParseDisplayName(pc(&p), None, &mut item, 0, None).is_ok() {
                    let _ = SHOpenFolderAndSelectItems(item, None, 0);
                    CoTaskMemFree(Some(item.cast()));
                }
            }
            thumb_out();
        }
        4 => match queue_thumbnail_copy(path.clone()) {
            Ok(()) => thumb_out(),
            Err(error) => thumbnail_copy_error(&path, &error),
        },
        5 => {
            if recycle_capture(h, Path::new(&path), video) {
                destroy_thumb();
            }
        }
        6 => thumb_out(),
        7 => unsafe {
            destroy_thumb();
            let _ = DwmFlush();
            let _ = PostMessageW(a().msg, a().wm_captura, WPARAM(retake as usize), LPARAM(FLAG_FILE));
        },
        8 => {
            destroy_thumb();
            history::show();
        }
        9 => {
            shell_open(&path, None);
            destroy_thumb();
        }
        _ => {}
    }
}
fn capture_properties(owner: HWND, path: &std::path::Path) {
    let value = wz(&path.to_string_lossy());
    if !unsafe { SHObjectProperties(owner, SHOP_FILEPATH, pc(&value), None) }.as_bool() {
        capture_error(&localized("Não foi possível abrir as informações do arquivo.", "Couldn’t open file information.", "Impossible d’ouvrir les informations du fichier."), &path.to_string_lossy());
    }
}
fn open_preview(path: &str, video: bool) {
    if video {
        video_studio::show(path);
    } else if path.to_ascii_lowercase().ends_with(".gif") {
        pinned_image::play_gif(std::path::Path::new(path));
    } else {
        open_shot(path);
    }
}
fn restore_preview(path: &std::path::Path, video: bool) {
    let Some(filename) = path.to_str() else { return };
    let image = if video {
        shell_thumbnail(filename, 540, SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY)
            .map(|(width, height, pixels)| Img { w: width as i32, h: height as i32, px: pixels, alpha: false })
    } else {
        pinned_image::load(path)
    };
    let mut cursor = POINT::default();
    unsafe { let _ = GetCursorPos(&mut cursor); }
    let monitors = monitors();
    if let (Some(image), Some(monitor)) = (image, monitors.iter().find(|monitor| in_rc(&monitor.rc, cursor)).or(monitors.first())) {
        show_preview(&image, filename, monitor, 0);
    }
}
fn thumb_drag(h: HWND) {
    let path = {
        let t = a().thumb.as_mut().unwrap();
        t.dragging = true;
        t.path.clone()
    };
    unsafe {
        let p = wz(&path);
        if let Ok(si) = SHCreateItemFromParsingName::<_, _, IShellItem>(pc(&p), None) {
            if let Ok(dobj) = si.BindToHandler::<_, IDataObject>(None, &BHID_DataObject) {
                let _ = ShowWindow(h, SW_HIDE);
                let r = SHDoDragDrop(h, &dobj, None, DROPEFFECT_COPY);
                let eff = r.as_ref().copied().unwrap_or(DROPEFFECT_NONE);
                let hr = r.map(|_| ());
                if a().thumb.is_none() {
                    return;
                }
                if hr.is_ok() && eff != DROPEFFECT_NONE {
                    destroy_thumb();
                    return;
                }
                let thumb = a().thumb.as_mut().unwrap();
                thumb.stay_until = thumb.stay_until.max(now_ms() + 3000.0);
            }
        }
    }
    if let Some(t) = a().thumb.as_mut() {
        t.dragging = false;
        t.down = false;
    }
    thumb_place();
}
extern "system" fn thumb_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if A.get().is_none() || a().thumb.is_none() {
            return DefWindowProcW(h, m, w_, l);
        }
        let t = a().thumb.as_mut().unwrap();
        if t.phase == 2 {
            match m {
                WM_NCHITTEST => return LRESULT(HTTRANSPARENT as isize),
                WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP => return LRESULT(0),
                _ => {}
            }
        }
        match m {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_TIMER => thumb_tick(),
            WM_MOUSEMOVE => {
                if !t.hover {
                    let mut tm = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut tm);
                    t.hover = true;
                }
                if t.down && t.phase != 2 {
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    let (dx, dy) = (p.x - t.down_pt.x, p.y - t.down_pt.y);
                    if !t.decided && dx.abs() + dy.abs() > (6.0 * t.sc) as i32 {
                        t.decided = true;
                        if dx as f32 * t.side > dy.abs() as f32 * 1.3 {
                            t.swipe = true; // para fora da tela: guardar
                        } else {
                            thumb_drag(h); // para os lados/cima: arrastar o arquivo
                            return LRESULT(0);
                        }
                    }
                    if t.swipe {
                        t.off = (dx as f32 * t.side).max(0.0) * t.side;
                        thumb_place();
                    }
                }
            }
            0x02A3 /* WM_MOUSELEAVE */ => {
                t.hover = false;
                t.stay_until = t.stay_until.max(now_ms() + 1500.0);
            }
            WM_LBUTTONDOWN => {
                t.close_down = t.close_button && thumb_close_hit(t, l);
                if t.close_down {
                    SetCapture(h);
                    return LRESULT(0);
                }
                t.action_down = thumb_action_at(t, l);
                if t.action_down.is_some() {
                    SetCapture(h);
                    return LRESULT(0);
                }
                t.down = true;
                t.decided = false;
                t.swipe = false;
                let _ = GetCursorPos(&mut t.down_pt);
                SetCapture(h);
            }
            WM_LBUTTONUP => {
                if std::mem::take(&mut t.close_down) {
                    let hit = thumb_close_hit(t, l);
                    if GetCapture() == h {
                        let _ = ReleaseCapture();
                    }
                    if hit {
                        thumb_out();
                    }
                    return LRESULT(0);
                }
                if let Some(action) = t.action_down.take() {
                    let hit = thumb_action_at(t, l) == Some(action);
                    if GetCapture() == h {
                        let _ = ReleaseCapture();
                    }
                    if hit {
                        thumb_action(h, action);
                    }
                    return LRESULT(0);
                }
                let was = t.down;
                t.down = false;
                if GetCapture() == h {
                    let _ = ReleaseCapture();
                }
                let Some(t) = a().thumb.as_mut().filter(|_| was) else { return LRESULT(0) };
                if t.swipe {
                    t.swipe = false;
                    if t.off.abs() > 30.0 * t.sc {
                        thumb_out();
                    } else {
                        t.off = 0.0;
                    }
                    thumb_place();
                } else if !t.decided {
                    // clique: abre na Pré-Visualização (como no Mac) e a miniatura some
                    let (p, video) = (t.path.clone(), t.video);
                    open_preview(&p, video);
                    destroy_thumb();
                }
            }
            WM_RBUTTONUP => thumb_menu(h),
            WM_CAPTURECHANGED => {
                t.action_down = None;
                if t.down && !t.dragging {
                    t.down = false;
                    if t.swipe {
                        t.swipe = false;
                        t.off = 0.0;
                    }
                }
            }
            _ => return DefWindowProcW(h, m, w_, l),
        }
        LRESULT(0)
    }
}
fn thumb_actions(thumb: &Thumb) -> &'static [(i32, &'static str)] {
    if thumb.video || thumb.path.to_ascii_lowercase().ends_with(".gif") {
        &[(1, "\u{e8a7}"), (5, "\u{e74d}")]
    } else {
        &[(1, "\u{e8a7}"), (4, "\u{e8c8}"), (5, "\u{e74d}")]
    }
}

fn thumb_action_at(thumb: &Thumb, point: LPARAM) -> Option<i32> {
    let x = get_x_lparam(point) as f32 - thumb.margin;
    let y = get_y_lparam(point) as f32 - thumb.margin - thumb.img_h - 2.0 * thumb.inset;
    if !(0.0..thumb.card_width).contains(&x) || !(0.0..thumb.footer).contains(&y) {
        return None;
    }
    let actions = thumb_actions(thumb);
    actions.get((x / (thumb.card_width / actions.len() as f32)) as usize).map(|(id, _)| *id)
}

fn thumb_close_hit(thumb: &Thumb, point: LPARAM) -> bool {
    let c = thumb.margin + thumb.card_width;
    let radius = 11.0 * thumb.sc;
    (get_x_lparam(point) as f32 - c).powi(2) + (get_y_lparam(point) as f32 - thumb.margin).powi(2) <= radius * radius
}
fn show_preview(im: &Img, path: &str, m: &Mon, retake: i32) {
    destroy_thumb();
    let sc = m.sc;
    let preferences = a().cfg.preferences;
    let size = preferences.thumbnail_size();
    let (box_w, box_h) = (230.0 * sc * size, 150.0 * sc * size);
    let k = (box_w / im.w as f32).min(box_h / im.h as f32).min(1.0);
    let (img_w, img_h) = ((im.w as f32 * k).round().max(24.0 * sc), (im.h as f32 * k).round().max(24.0 * sc));
    let margin = (18.0 * sc).round();
    let inset = (4.0 * sc).round();
    let footer = (34.0 * sc).round();
    let card_width = (img_w + 2.0 * inset).max((136.0 * sc).round());
    let card_height = img_h + 2.0 * inset + footer;
    let (ww, hh) = ((card_width + 2.0 * margin) as i32, (card_height + 2.0 * margin) as i32);
    let video = path.to_ascii_lowercase().ends_with(".mp4");
    let mut t = Box::new(Thumb { path: path.to_string(), video, retake, sc, img_w, img_h, margin, inset, card_width, footer,
        duration: preferences.duration(), close_button: preferences.close_button, ..Default::default() });
    if !t.l.create(w!("SequoiaCapturaMiniatura"), Some(thumb_proc), ww, hh, WS_EX_NOACTIVATE) {
        t.l.destroy();
        return;
    }
    unsafe {
        let rt = t.l.rt.clone().unwrap();
        // a imagem reduzida (WIC, alta qualidade) e pré-multiplicada para o Direct2D
        let bmp = (|| {
            let wb = wic().CreateBitmapFromMemory(im.w as u32, im.h as u32, &GUID_WICPixelFormat32bppBGRA, im.w as u32 * 4, &im.px).ok()?;
            let cv = wic().CreateFormatConverter().ok()?;
            cv.Initialize(&wb, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
            let scl = wic().CreateBitmapScaler().ok()?;
            scl.Initialize(&cv, img_w as u32, img_h as u32, WICBitmapInterpolationModeHighQualityCubic).ok()?;
            rt.CreateBitmapFromWicBitmap(&scl, None).ok()
        })();
        let bits = std::slice::from_raw_parts_mut(t.l.bits as *mut u8, (ww * hh * 4) as usize);
        let sig = 7.0 * sc;
        let (ax, ay) = (profile(ww, margin, margin + card_width, sig), profile(hh, margin + 3.0 * sc, margin + card_height + 3.0 * sc, sig));
        for y in 0..hh as usize {
            for x in 0..ww as usize {
                bits[(y * ww as usize + x) * 4 + 3] = (255.0 * 0.39 * ax[x] * ay[y]).round() as u8;
            }
        }
        let Ok(br) = rt.CreateSolidColorBrush(&col(1.0, 1.0, 1.0, 1.0), None) else { return };
        rt.BeginDraw();
        let dark = app2d::dark();
        let card = rf(margin, margin, margin + card_width, margin + card_height);
        br.SetColor(&if dark { rgb(41, 42, 48, 1.0) } else { rgb(247, 248, 252, 1.0) });
        rt.FillRoundedRectangle(&rr(card, 13.0 * sc, 13.0 * sc), &br);
        let left = margin + (card_width - img_w) / 2.0;
        let top = margin + inset;
        let r = rf(left, top, left + img_w, top + img_h);
        let rad = 8.0 * sc;
        if let Some(b) = bmp {
            if let Ok(bb) = rt.CreateBitmapBrush(&b, None, None) {
                bb.SetTransform(&mat::trans(r.left, r.top));
                bb.SetInterpolationMode(D2D1_BITMAP_INTERPOLATION_MODE_LINEAR);
                rt.FillRoundedRectangle(&rr(r, rad, rad), &bb);
            }
        }
        if !im.alpha {
            br.SetColor(&col(1.0, 1.0, 1.0, 0.55));
            rt.DrawRoundedRectangle(&rr(inflate(r, -0.5), rad, rad), &br, 1.0, None);
            br.SetColor(&col(0.0, 0.0, 0.0, 0.18));
            rt.DrawRoundedRectangle(&rr(inflate(r, 0.5), rad + 0.5, rad + 0.5), &br, 1.0, None);
        }
        if video {
            let c = pt((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
            br.SetColor(&col(0.0, 0.0, 0.0, 0.62));
            rt.FillEllipse(&ell(c, 21.0 * sc, 21.0 * sc), &br);
            let caption = fmt(20.0 * sc, DWRITE_FONT_WEIGHT_MEDIUM);
            if let Ok(draw) = rt.cast::<ID2D1RenderTarget>() {
                text(&draw, &br, "▶", &caption, rf(c.x - 19.0 * sc, c.y - 20.0 * sc, c.x + 23.0 * sc, c.y + 20.0 * sc), col(1.0, 1.0, 1.0, 0.98), DWRITE_TEXT_ALIGNMENT_CENTER);
            }
        }
        let foot_top = margin + 2.0 * inset + img_h;
        let line = if dark { rgb(78, 80, 90, 1.0) } else { rgb(216, 218, 227, 1.0) };
        let ink = if dark { rgb(237, 239, 249, 1.0) } else { rgb(40, 43, 52, 1.0) };
        br.SetColor(&line);
        rt.DrawLine(pt(card.left + inset, foot_top), pt(card.right - inset, foot_top), &br, 1.0 * sc, None);
        if let Ok(draw) = rt.cast::<ID2D1RenderTarget>() {
            let icons = app2d::fmt_full(17.0 * sc, DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER, false, Some("Segoe MDL2 Assets"));
            let actions = thumb_actions(&t);
            let section = card_width / actions.len() as f32;
            for (index, (_, glyph)) in actions.iter().enumerate() {
                let x = card.left + section * index as f32;
                if index > 0 {
                    br.SetColor(&line);
                    rt.DrawLine(pt(x, foot_top + 8.0 * sc), pt(x, card.bottom - 8.0 * sc), &br, 1.0 * sc, None);
                }
                text(&draw, &br, glyph, &icons, rf(x, foot_top, x + section, card.bottom), ink, DWRITE_TEXT_ALIGNMENT_CENTER);
            }
        }
        if t.close_button {
            let center = pt(card.right, card.top);
            let radius = 10.0 * sc;
            br.SetColor(&col(0.10, 0.10, 0.11, 0.90));
            rt.FillEllipse(&ell(center, radius, radius), &br);
            br.SetColor(&col(1.0, 1.0, 1.0, 0.94));
            let arm = 3.2 * sc;
            rt.DrawLine(pt(center.x - arm, center.y - arm), pt(center.x + arm, center.y + arm), &br, 1.4 * sc, None);
            rt.DrawLine(pt(center.x + arm, center.y - arm), pt(center.x - arm, center.y + arm), &br, 1.4 * sc, None);
        }
        let _ = rt.EndDraw(None, None);
    }
    let gap = (14.0 * sc).round() as i32;
    (t.home, t.side) = preferences.thumbnail_origin(m.work, gap, margin as i32, card_width as i32, card_height as i32);
    t.phase = 0;
    t.t0 = now_ms();
    t.off = 70.0 * sc * t.side;
    let th = t.l.h;
    a().thumb = Some(t);
    thumb_place();
    unsafe {
        SetTimer(th, 1, 15, None);
    }
}

// ---------------------------------------------------------------- janela de mensagens e início
extern "system" fn msg_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if A.get().is_none() {
            return DefWindowProcW(h, m, w_, l);
        }
        if m == a().wm_captura && m != 0 {
            let Ok(kind) = i32::try_from(w_.0) else { return LRESULT(0) };
            if kind == SHOW_HISTORY_STRIP {
                if ss().on {
                    end_session();
                }
                let anchor = POINT { x: l.0 as i32, y: ((l.0 as u64) >> 32) as i32 };
                history::show_quick(anchor);
                return LRESULT(0);
            }
            if l.0 & !(FLAG_CLIPBOARD | FLAG_FILE | FLAG_MONITOR | FLAG_DIRECT) != 0 {
                return LRESULT(0);
            }
            match kind {
                0 if a().recording.is_some() => {
                    a().exit_after_recording = true;
                    finish_recording(false);
                }
                0 => PostQuitMessage(0),
                SHOW_HISTORY | SHOW_SHORTCUTS => {
                    if ss().on {
                        end_session();
                    }
                    if kind == SHOW_HISTORY { history::show(); } else { hotkey_ui::show(); }
                }
                UNLOCK_PINS => pinned_image::unlock_all(),
                CLOSE_PINS => pinned_image::close_all(),
                RESTORE_THUMBNAIL => history::restore_latest(),
                STOP_RECORDING if a().recording.is_some() => finish_recording(false),
                STOP_RECORDING if a().count.as_ref().is_some_and(|c| c.j.kind == JobKind::Recording) => cancel_countdown(),
                PAUSE_RECORDING => pause_recording(true),
                RESUME_RECORDING => pause_recording(false),
                3..=RECORD_REGION | RECORD_WINDOW | SCROLL_VERTICAL..=SCAN_QR
                    if a().recording.is_none() && a().count.is_none() && !scroll_capture::active() => {
                    if ss().on {
                        if kind == 5 && ss().bar {
                            return LRESULT(0);
                        }
                        end_session();
                    }
                    start_session(kind, l.0);
                }
                _ => {}
            }
            return LRESULT(0);
        }
        match m {
            WM_HOTKEY => {
                use hotkeys::Action::*;
                if let Some(action) = hotkeys::dispatch(w_, l) {
                    let (kind, flags) = match action {
                        ScreenshotScreen => (3, FLAG_MONITOR),
                        ScreenshotWindow => (CAPTURE_WINDOW, 0),
                        ScreenshotRegion => (4, 0),
                        RecordScreen => (RECORD_SCREEN, FLAG_DIRECT),
                        RecordWindow => (RECORD_WINDOW, FLAG_DIRECT),
                        RecordRegion => (RECORD_REGION, FLAG_DIRECT),
                        CaptureBar => (5, 0),
                        StopRecording => (STOP_RECORDING, 0),
                        History => (SHOW_HISTORY, 0),
                        ScrollVertical => (SCROLL_VERTICAL, 0),
                        ScrollHorizontal => (SCROLL_HORIZONTAL, 0),
                        ExtractText => (EXTRACT_TEXT, 0),
                        ScanQr => (SCAN_QR, 0),
                    };
                    let _ = PostMessageW(h, a().wm_captura, WPARAM(kind as usize), LPARAM(flags));
                }
            }
            WM_APP_KEY => on_key(w_.0 as u16, l.0 != 0),
            WM_APP_THUMB_COPIED => {
                if let Some((path, result)) = a().thumbnail_copies.as_ref().and_then(|copies| copies.result()) {
                    match result {
                        Ok(()) => {
                            history::copied(&path);
                            avisa_shell(true);
                        }
                        Err(error) => thumbnail_copy_error(&path, &error.to_string()),
                    }
                }
            }
            WM_TIMER if w_.0 == T_COUNT => tick_count(),
            WM_TIMER if w_.0 == T_RECORDING => tick_recording(),
            WM_DISPLAYCHANGE => {
                end_session();
                destroy_overlays();
                cancel_countdown();
                finish_recording(false);
                scroll_capture::close(false);
            }
            _ => return DefWindowProcW(h, m, w_, l),
        }
        LRESULT(0)
    }
}

/// --foto: a barra do Win+Shift+5 desenhada sobre uma tela sintética (degradê com "janelas"), sem foto da tela real
fn foto_barra(caminho: &str) -> Result<()> {
    let mons = monitors();
    let m = *mons.iter().find(|m| m.primary).unwrap_or(&mons[0]);
    let (ww, hh) = (m.rc.right - m.rc.left, m.rc.bottom - m.rc.top);
    let mut px = vec![0u8; (ww * hh * 4) as usize];
    for y in 0..hh {
        for x in 0..ww {
            let i = ((y * ww + x) * 4) as usize;
            let (fx, fy) = (x as f32 / ww as f32, y as f32 / hh as f32);
            let janela = (fx > 0.12 && fx < 0.46 && fy > 0.15 && fy < 0.62) || (fx > 0.52 && fx < 0.88 && fy > 0.3 && fy < 0.8);
            let (r, g, b) = if janela { (236.0, 236.0, 240.0) } else { (40.0 + 120.0 * fx, 70.0 + 90.0 * fy, 160.0 + 60.0 * (1.0 - fx)) };
            px[i..i + 4].copy_from_slice(&[b as u8, g as u8, r as u8, 255]);
        }
    }
    let s = ss();
    s.mons = mons.clone();
    s.shot = Shot { vr: m.rc, img: Img { w: ww, h: hh, px, alpha: false }, ..Default::default() };
    s.on = true;
    s.bar = true;
    s.mode = Mode::Region;
    s.sel = default_sel();
    s.has_sel = true;
    s.cur = POINT { x: s.sel.right + 60, y: s.sel.top + 40 };
    s.hot = B_CAPTURE as i32;
    layout_bar(&m);
    unsafe {
        let bmp = wic().CreateBitmap(ww as u32, hh as u32, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let props = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
        let rt: ID2D1RenderTarget = d2d().CreateWicBitmapRenderTarget(&bmp, &props)?;
        let mut o = Ov { m, rt: Some(rt.clone()), ..Default::default() };
        make_dash(&mut o);
        upload(&mut o);
        rt.BeginDraw();
        render_into(&rt, &o, true);
        rt.EndDraw(None, None)?;
        salvar_png(&bmp, caminho)
    }
}
/// --foto-sombra: uma janela sintética com os cantos do Windows 11 e a sombra do Mac (o PNG transparente da captura)
fn foto_sombra(caminho: &str) -> bool {
    let (ww, hh) = (420, 280);
    let mut px = vec![0u8; ww * hh * 4];
    for y in 0..hh {
        for x in 0..ww {
            let c: [u8; 4] = if y < 40 { [235, 235, 235, 255] } else if (x / 30 + y / 30) % 2 == 0 { [250, 250, 250, 255] } else { [220, 228, 240, 255] };
            px[(y * ww + x) * 4..][..4].copy_from_slice(&c);
        }
    }
    let mut im = Img { w: ww as i32, h: hh as i32, px, alpha: true };
    corners(&mut im, 8.0);
    let im = with_shadow(&im, 1.0);
    save_png(&im, 96.0, caminho)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (mut kind, mut flags) = (0, 0isize);
    for x in &args {
        match x.as_str() {
            "/3" | "--tela" => kind = 3,
            "/4" | "--regiao" => kind = 4,
            "/5" | "--barra" => kind = 5,
            "--janela" => kind = CAPTURE_WINDOW,
            "--gravar-tela" => kind = RECORD_SCREEN,
            "--gravar-janela" => kind = RECORD_WINDOW,
            "--gravar-regiao" => kind = RECORD_REGION,
            "--parar-gravacao" => kind = STOP_RECORDING,
            "--pause-gravacao" => kind = PAUSE_RECORDING,
            "--retomar-gravacao" => kind = RESUME_RECORDING,
            "--historico" => kind = SHOW_HISTORY,
            "--unlock-pins" => kind = UNLOCK_PINS,
            "--close-pins" => kind = CLOSE_PINS,
            "--restore-thumbnail" => kind = RESTORE_THUMBNAIL,
            "--rolagem-vertical" | "--scroll-vertical" => kind = SCROLL_VERTICAL,
            "--rolagem-horizontal" | "--scroll-horizontal" => kind = SCROLL_HORIZONTAL,
            "--copiar-texto" | "--extract-text" => kind = EXTRACT_TEXT,
            "--ler-qr" | "--scan-qr" => kind = SCAN_QR,
            "--raccourcis" | "--atalhos" => kind = SHOW_SHORTCUTS,
            "/c" | "--copiar" => flags |= FLAG_CLIPBOARD,
            "--pasta-capturas" => flags |= FLAG_FILE,
            "/sair" | "--sair" => kind = -1,
            _ => {}
        }
    }
    if let Some(anchor) = arg_valor("--historico-rapido") {
        let Some((x, y)) = anchor.split_once(',') else { return };
        let (Ok(x), Ok(y)) = (x.parse::<i32>(), y.parse::<i32>()) else { return };
        kind = SHOW_HISTORY_STRIP;
        flags = (((y as u32 as u64) << 32) | x as u32 as u64) as isize;
    }
    let foto = arg_valor("--foto");
    let foto_sombra_p = arg_valor("--foto-sombra");
    let teste = foto.is_some() || foto_sombra_p.is_some();
    let wm_captura = reg_msg("SequoiaCaptura");
    unsafe {
        if !teste {
            let _ = CreateMutexW(None, true, w!("SequoiaCapturaUmaInstancia"));
            if GetLastError() == ERROR_ALREADY_EXISTS {
                // já residente: repassa o pedido
                if kind != 0 {
                    let deadline = Instant::now() + Duration::from_secs(8);
                    while Instant::now() < deadline {
                        if find_window("SequoiaCapturaMsg").is_some_and(|wd| {
                            if kind == SHOW_HISTORY_STRIP {
                                let mut pid = 0;
                                GetWindowThreadProcessId(wd, Some(&mut pid));
                                if pid != 0 {
                                    let _ = AllowSetForegroundWindow(pid);
                                }
                            }
                            PostMessageW(wd, wm_captura, WPARAM(kind.max(0) as usize), LPARAM(flags)).is_ok()
                        }) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(40));
                    }
                    std::process::exit(1);
                }
                return;
            }
            if matches!(kind, -1 | STOP_RECORDING | PAUSE_RECORDING | RESUME_RECORDING) {
                return;
            }
        }
    }
    if !app2d::init() {
        std::process::exit(1);
    }
    unsafe {
        let _ = OleInitialize(None);
    }
    let Ok(wic) = (unsafe { CoCreateInstance::<_, IWICImagingFactory>(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }) else { std::process::exit(1) };
    let family = app2d::family();
    *A.get() = Some(App {
        wic,
        family,
        fonts: Vec::new(),
        cfg: if teste { Cfg::default() } else { load_cfg() },
        msg: HWND::default(),
        wm_captura,
        ov: Vec::new(),
        s: Sess::default(),
        cross: HCURSOR::default(),
        camera: HCURSOR::default(),
        cursor_sc: 0.0,
        count: None,
        recording: None,
        exit_after_recording: false,
        thumb: None,
        thumbnail_copies: None,
        foto: teste,
    });
    if let Some(p) = foto {
        println!("foto: {p} {:?}", foto_barra(&p));
        return;
    }
    if let Some(p) = foto_sombra_p {
        println!("foto-sombra: {p} {}", foto_sombra(&p));
        return;
    }
    unsafe {
        let hi: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(msg_proc), hInstance: hi, lpszClassName: w!("SequoiaCapturaMsg"), ..Default::default() };
        RegisterClassExW(&wc);
        let msg = CreateWindowExW(WS_EX_TOOLWINDOW, w!("SequoiaCapturaMsg"), w!("Captura de Tela"), WS_POPUP, 0, 0, 0, 0, None, None, hi, None).unwrap_or_default();
        a().msg = msg;
        app2d::s().wnd = msg;
        hotkeys::init(msg);
        let _ = ChangeWindowMessageFilterEx(msg, wm_captura, MSGFLT_ALLOW, None); // o Shell pode estar com outro nível de integridade
        // aquece o que demora na primeira vez (janelas por monitor, alvos do Direct2D, ponteiros)
        ensure_cursors();
        ensure_overlays(&monitors());
        if kind > 0 {
            let _ = PostMessageW(msg, wm_captura, WPARAM(kind as usize), LPARAM(flags));
        }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            if hotkey_ui::handle_message(&m) || video_studio::handle_message(&m) {
                continue;
            }
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        end_session();
        scroll_capture::close(false);
        cancel_countdown();
        destroy_thumb();
        history::close();
        video_studio::close();
        hotkeys::shutdown();
        destroy_overlays();
        comum::capture_paint::release_resources();
        let _ = DestroyWindow(msg);
        tahoe::shutdown();
        OleUninitialize();
    }
}

#[cfg(test)]
mod image_codec_tests {
    use super::*;

    #[test]
    fn window_capture_preserves_transparency_or_composes_optional_padding_on_a_solid_background() {
        let frame = || Img {
            w: 2, h: 1, px: vec![0, 0, 0, 0, 0, 128, 240, 128], alpha: true,
        };
        let plain = window_backdrop(frame(), 0, None);
        assert_eq!((plain.w, plain.h, plain.alpha), (2, 1, true));

        let transparent = window_backdrop(frame(), 1, None);
        assert_eq!((transparent.w, transparent.h, transparent.alpha), (4, 3, true));
        let pixel = |img: &Img, x, y| <[u8; 4]>::try_from(&img.px[((y * img.w + x) * 4) as usize..][..4]).unwrap();
        assert_eq!(pixel(&transparent, 0, 0), [0, 0, 0, 0]);
        assert_eq!(pixel(&transparent, 2, 1), [0, 128, 240, 128]);

        let backdrop = window_backdrop(frame(), 1, Some([255, 255, 255]));
        assert_eq!((backdrop.w, backdrop.h, backdrop.alpha), (4, 3, false));
        assert_eq!(pixel(&backdrop, 0, 0), [255, 255, 255, 255]);
        assert_eq!(pixel(&backdrop, 1, 1), [255, 255, 255, 255]);
        assert_eq!(pixel(&backdrop, 2, 1), [127, 191, 247, 255]);
    }

    #[test]
    fn wic_writes_true_jpeg_with_selected_quality_dimensions_and_dpi() {
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
            let (width, height) = (128i32, 96i32);
            let mut px = vec![255; (width * height * 4) as usize];
            let mut noise = 7u32;
            for pixel in px.chunks_exact_mut(4) {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                pixel[..3].copy_from_slice(&noise.to_le_bytes()[1..]);
            }
            // Transparent screenshot pixels are composited onto white for JPEG.
            for row in px.chunks_exact_mut(width as usize * 4) {
                row[..64].fill(0);
            }
            let image = Img { w: width, h: height, px, alpha: true };
            let encode = |quality| {
                let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true).unwrap();
                encode_capture(&factory, &image, 144.0, &stream, Some(quality)).unwrap();
                let mut status = STATSTG::default();
                stream.Stat(&mut status, STATFLAG_NONAME).unwrap();
                let mem = GetHGlobalFromStream(&stream).unwrap();
                let header = std::slice::from_raw_parts(GlobalLock(mem).cast::<u8>(), 3);
                assert_eq!(header, [0xFF, 0xD8, 0xFF]);
                let _ = GlobalUnlock(mem);
                stream.Seek(0, STREAM_SEEK_SET, None).unwrap();
                let file = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).unwrap();
                assert_eq!(file.GetContainerFormat().unwrap(), GUID_ContainerFormatJpeg);
                let frame = file.GetFrame(0).unwrap();
                let (mut w, mut h) = (0, 0);
                frame.GetSize(&mut w, &mut h).unwrap();
                assert_eq!((w, h), (width as u32, height as u32));
                let (mut x, mut y) = (0.0, 0.0);
                frame.GetResolution(&mut x, &mut y).unwrap();
                assert_eq!((x, y), (144.0, 144.0));
                let decoded = factory.CreateFormatConverter().unwrap();
                decoded.Initialize(&frame, &GUID_WICPixelFormat24bppBGR, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).unwrap();
                let mut white = [0; 3];
                decoded.CopyPixels(&WICRect { X: 4, Y: 40, Width: 1, Height: 1 }, 3, &mut white).unwrap();
                assert!(white.iter().all(|&channel| channel > 240));
                status.cbSize
            };
            assert!(encode(95) > encode(50));
            drop(factory);
            if com { CoUninitialize(); }
        }
    }
}
