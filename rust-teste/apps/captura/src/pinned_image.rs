//! Imagens de referência flutuantes. Uma janela por captura, sempre no topo.

use super::*;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;

const CLASS: PCWSTR = w!("WacOSPinnedCapture");

struct Pin {
    image: Img,
    opacity: u8,
    locked: bool,
    animation: Option<Animation>,
}

struct Animation {
    decoder: IWICBitmapDecoder,
    frame: u32,
    total: u32,
}

thread_local! {
    static PINS: RefCell<BTreeMap<isize, Pin>> = const { RefCell::new(BTreeMap::new()) };
}

pub(super) fn load(path: &Path) -> Option<Img> {
    unsafe { decode(&decoder(path)?.GetFrame(0).ok()?) }
}

unsafe fn decoder(path: &Path) -> Option<IWICBitmapDecoder> {
    let filename = wz(path.to_str()?);
    wic()
        .CreateDecoderFromFilename(
            pc(&filename),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )
        .ok()
}

unsafe fn decode(frame: &IWICBitmapFrameDecode) -> Option<Img> {
    let converter = wic().CreateFormatConverter().ok()?;
    converter
        .Initialize(
            frame,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;
    let (mut width, mut height) = (0u32, 0u32);
    converter.GetSize(&mut width, &mut height).ok()?;
    let bytes = width.checked_mul(height)?.checked_mul(4)?;
    if width == 0 || height == 0 || bytes > 160 * 1024 * 1024 {
        return None;
    }
    let mut pixels = vec![0; bytes as usize];
    converter
        .CopyPixels(std::ptr::null(), width * 4, &mut pixels)
        .ok()?;
    // A janela tem fundo opaco. Componha a transparência antes de usar StretchDIBits.
    for pixel in pixels.chunks_exact_mut(4) {
        let behind = 30 * (255 - u16::from(pixel[3])) / 255;
        for value in &mut pixel[..3] {
            *value = u16::from(*value).saturating_add(behind).min(255) as u8;
        }
        pixel[3] = 255;
    }
    Some(Img {
        w: width as i32,
        h: height as i32,
        px: pixels,
        alpha: false,
    })
}

pub(super) fn show(path: &Path) {
    let Some(image) = load(path) else {
        recording_error(&localized(
            "Não foi possível abrir a imagem.",
            "Could not open the image.",
            "Impossible d’ouvrir l’image.",
        ));
        return;
    };
    open_window(path, image, None, 0);
}

pub(super) fn play_gif(path: &Path) {
    let loaded = unsafe {
        (|| {
            let decoder = decoder(path)?;
            let total = decoder.GetFrameCount().ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let image = decode(&frame)?;
            let delay = frame_delay(&frame);
            Some((
                image,
                Animation {
                    decoder,
                    frame: 0,
                    total,
                },
                delay,
            ))
        })()
    };
    if let Some((image, animation, delay)) = loaded {
        open_window(path, image, Some(animation), delay);
    } else {
        recording_error(&localized(
            "Não foi possível reproduzir o GIF.",
            "Could not play the GIF.",
            "Impossible de lire le GIF.",
        ));
    }
}

unsafe fn frame_delay(frame: &IWICBitmapFrameDecode) -> u32 {
    let centis = frame
        .GetMetadataQueryReader()
        .ok()
        .and_then(|reader| {
            let mut value = PROPVARIANT::default();
            reader
                .GetMetadataByName(w!("/grctlext/Delay"), &mut value)
                .ok()?;
            u16::try_from(&value).ok()
        })
        .unwrap_or(10);
    (u32::from(centis) * 10).max(20)
}

fn open_window(path: &Path, image: Img, animation: Option<Animation>, delay: u32) {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(window_proc),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&class);
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let monitors = monitors();
        let Some(monitor) = monitors
            .iter()
            .find(|monitor| in_rc(&monitor.rc, point))
            .or(monitors.first())
        else {
            return;
        };
        let work = monitor.work;
        let scale = (0.50 * (work.right - work.left) as f32 / image.w as f32)
            .min(0.60 * (work.bottom - work.top) as f32 / image.h as f32)
            .min(monitor.sc);
        let width = (image.w as f32 * scale).round().max(175.0 * monitor.sc) as i32;
        let height = (image.h as f32 * scale).round().max(110.0 * monitor.sc) as i32;
        let title = wz(path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("WacOS Capture"));
        let ex = if animation.is_some() {
            WS_EX_LAYERED
        } else {
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW
        };
        let Ok(window) = CreateWindowExW(
            ex,
            CLASS,
            pc(&title),
            WS_CAPTION | WS_THICKFRAME | WS_SYSMENU,
            (point.x + 14).clamp(work.left, (work.right - width).max(work.left)),
            (point.y + 14).clamp(work.top, (work.bottom - height).max(work.top)),
            width,
            height,
            None,
            None,
            instance,
            None,
        ) else {
            return;
        };
        PINS.with_borrow_mut(|pins| {
            pins.insert(
                window.0 as isize,
                Pin {
                    image,
                    opacity: 255,
                    locked: false,
                    animation,
                },
            );
        });
        let dark: i32 = i32::from(app2d::dark());
        let _ = DwmSetWindowAttribute(
            window,
            DWMWINDOWATTRIBUTE(20),
            (&dark as *const i32).cast(),
            4,
        );
        let _ = SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA);
        let _ = ShowWindow(window, SW_SHOWNORMAL);
        if delay != 0 {
            SetTimer(window, 1, delay, None);
        }
    }
}

unsafe fn lock(window: HWND) {
    let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
    SetWindowLongPtrW(window, GWL_EXSTYLE, style | WS_EX_TRANSPARENT.0 as isize);
    let _ = SetWindowPos(
        window,
        None,
        0,
        0,
        0,
        0,
        SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
    );
}

pub(super) fn unlock_all() {
    let windows = PINS.with_borrow_mut(|pins| {
        pins.iter_mut()
            .filter_map(|(&window, pin)| {
                std::mem::replace(&mut pin.locked, false).then_some(HWND(window as *mut _))
            })
            .collect::<Vec<_>>()
    });
    for window in windows {
        unsafe {
            let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
            SetWindowLongPtrW(window, GWL_EXSTYLE, style & !(WS_EX_TRANSPARENT.0 as isize));
            let _ = SetWindowPos(
                window,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
    }
}

pub(super) fn close_all() {
    let windows = PINS.with_borrow(|pins| {
        pins.iter()
            .filter(|(_, pin)| pin.animation.is_none())
            .map(|(&window, _)| HWND(window as *mut _))
            .collect::<Vec<_>>()
    });
    for window in windows {
        unsafe {
            let _ = DestroyWindow(window);
        }
    }
}

unsafe fn paint(window: HWND) {
    let mut paint = PAINTSTRUCT::default();
    let dc = BeginPaint(window, &mut paint);
    let mut bounds = RECT::default();
    let _ = GetClientRect(window, &mut bounds);
    let background = CreateSolidBrush(app2d::colorref(30, 30, 30));
    FillRect(dc, &bounds, background);
    let _ = DeleteObject(background);
    PINS.with_borrow(|pins| {
        let Some(pin) = pins.get(&(window.0 as isize)) else {
            return;
        };
        let image = &pin.image;
        let scale =
            (bounds.right as f32 / image.w as f32).min(bounds.bottom as f32 / image.h as f32);
        let (width, height) = (
            (image.w as f32 * scale).round() as i32,
            (image.h as f32 * scale).round() as i32,
        );
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: image.w,
                biHeight: -image.h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        SetStretchBltMode(dc, HALFTONE);
        StretchDIBits(
            dc,
            (bounds.right - width) / 2,
            (bounds.bottom - height) / 2,
            width,
            height,
            0,
            0,
            image.w,
            image.h,
            Some(image.px.as_ptr().cast()),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    });
    let _ = EndPaint(window, &paint);
}

unsafe fn menu(window: HWND, point: POINT) {
    let Some((opacity, locked)) = PINS.with_borrow(|pins| {
        pins.get(&(window.0 as isize))
            .filter(|pin| pin.animation.is_none())
            .map(|pin| (pin.opacity, pin.locked))
    }) else {
        return;
    };
    let opacity_items = [(255, "100%"), (217, "85%"), (166, "65%"), (102, "40%")];
    let items = [
        ctxmenu::Item::new(
            localized(
                "Bloquear e deixar os cliques passarem",
                "Lock and Click Through",
                "Verrouiller et laisser passer les clics",
            ),
            1,
        )
        .checked(locked),
        ctxmenu::Item::new(localized("Opacidade", "Opacity", "Opacité"), 0).sub(
            opacity_items
                .iter()
                .enumerate()
                .map(|(index, (alpha, label))| {
                    ctxmenu::Item::new(*label, 10 + index as i32).checked(opacity == *alpha)
                })
                .collect(),
        ),
        ctxmenu::Item::sep(),
        ctxmenu::Item::new(tr("Fechar"), 2),
    ];
    let selected = ctxmenu::show_items(window, point, &items);
    if selected == 2 {
        let _ = DestroyWindow(window);
    } else if selected == 1 {
        PINS.with_borrow_mut(|pins| {
            if let Some(pin) = pins.get_mut(&(window.0 as isize)) {
                pin.locked = true;
            }
        });
        lock(window);
    } else if let Some(&(alpha, _)) = opacity_items
        .get(selected.saturating_sub(10) as usize)
        .filter(|_| selected >= 10)
    {
        PINS.with_borrow_mut(|pins| {
            if let Some(pin) = pins.get_mut(&(window.0 as isize)) {
                pin.opacity = alpha;
            }
        });
        let _ = SetLayeredWindowAttributes(window, COLORREF(0), alpha, LWA_ALPHA);
    }
}

unsafe fn advance(window: HWND) {
    let delay = PINS.with_borrow_mut(|pins| {
        let pin = pins.get_mut(&(window.0 as isize))?;
        let animation = pin.animation.as_mut()?;
        let next = (animation.frame + 1) % animation.total.max(1);
        let frame = animation.decoder.GetFrame(next).ok()?;
        pin.image = decode(&frame)?;
        animation.frame = next;
        Some(frame_delay(&frame))
    });
    if let Some(delay) = delay {
        SetTimer(window, 1, delay, None);
        let _ = InvalidateRect(window, None, false);
    } else {
        let _ = KillTimer(window, 1);
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_PAINT => paint(window),
        WM_TIMER if wparam.0 == 1 => advance(window),
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => {
            let _ = InvalidateRect(window, None, false);
        }
        WM_DPICHANGED => {
            let bounds = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                window,
                None,
                bounds.left,
                bounds.top,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        WM_SYSCOMMAND if matches!(wparam.0 as u32 & 0xFFF0, SC_MOVE | SC_SIZE) => {
            if !PINS
                .with_borrow(|pins| pins.get(&(window.0 as isize)).is_some_and(|pin| pin.locked))
            {
                return DefWindowProcW(window, message, wparam, lparam);
            }
        }
        WM_CONTEXTMENU => {
            let mut point = POINT {
                x: get_x_lparam(lparam),
                y: get_y_lparam(lparam),
            };
            if lparam.0 == -1 {
                let _ = GetCursorPos(&mut point);
            }
            menu(window, point);
        }
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => {
            let _ = DestroyWindow(window);
        }
        WM_KEYDOWN
            if [VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN].contains(&VIRTUAL_KEY(wparam.0 as u16)) =>
        {
            if !PINS
                .with_borrow(|pins| pins.get(&(window.0 as isize)).is_some_and(|pin| pin.locked))
            {
                let mut bounds = RECT::default();
                let _ = GetWindowRect(window, &mut bounds);
                let step = if GetKeyState(VK_SHIFT.0 as i32) < 0 {
                    10
                } else {
                    1
                };
                let (dx, dy) = match VIRTUAL_KEY(wparam.0 as u16) {
                    VK_LEFT => (-step, 0),
                    VK_RIGHT => (step, 0),
                    VK_UP => (0, -step),
                    _ => (0, step),
                };
                let _ = SetWindowPos(
                    window,
                    None,
                    bounds.left + dx,
                    bounds.top + dy,
                    0,
                    0,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE,
                );
            }
        }
        WM_NCDESTROY => {
            PINS.with_borrow_mut(|pins| {
                pins.remove(&(window.0 as isize));
            });
            return DefWindowProcW(window, message, wparam, lparam);
        }
        _ => return DefWindowProcW(window, message, wparam, lparam),
    }
    LRESULT(0)
}
