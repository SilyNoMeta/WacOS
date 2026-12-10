//! Captura incremental de uma área rolada pelo usuário. O empilhamento só anexa
//! o trecho novo quando os conteúdos sobrepostos do quadro anterior coincidem.
use super::*;
use std::cell::RefCell;

const CLASS: PCWSTR = w!("WacOSScrollingCapture");
const LIMIT_PIXELS: usize = 48_000_000;
const MIN_OVERLAP: usize = 24;
const POLL: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Axis {
    Vertical,
    Horizontal,
}

impl Axis {
    fn dimensions(self, image: &Img) -> (usize, usize) {
        let (w, h) = (image.w as usize, image.h as usize);
        match self {
            Self::Vertical => (h, w),
            Self::Horizontal => (w, h),
        }
    }

    fn pixel(self, width: usize, along: usize, across: usize) -> usize {
        match self {
            Self::Vertical => (along * width + across) * 4,
            Self::Horizontal => (across * width + along) * 4,
        }
    }
}

fn fingerprints(frame: &Img, axis: Axis) -> Vec<[u32; 16]> {
    let (length, width) = axis.dimensions(frame);
    (0..length)
        .map(|line| {
            std::array::from_fn(|i| {
                // Scrollbar, fixed edge columns and borders are kept out of the match.
                let across = (width / 12 + i * (width - width / 6) / 16).min(width - 1);
                let at = axis.pixel(frame.w as usize, line, across);
                let [b, g, r, _]: [u8; 4] = frame.px[at..at + 4].try_into().unwrap();
                (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
            })
        })
        .collect()
}

fn line_matches(a: &[u32; 16], b: &[u32; 16]) -> bool {
    a.iter().zip(b).filter(|(a, b)| a == b).count() >= 14
}

fn find_shift(before: &[[u32; 16]], after: &[[u32; 16]]) -> Option<usize> {
    let length = before.len();
    let min_overlap = MIN_OVERLAP.max(length / 6);
    if length <= min_overlap {
        return None;
    }
    let score = |shift: usize| {
        let remain = length - shift;
        (0..32)
            .map(|sample| {
                let i = (sample * 2 + 1) * remain / 64;
                line_matches(&before[i + shift], &after[i])
            })
            .filter(|&matched| matched)
            .count()
    };
    let stationary = score(0);
    if stationary >= 29 {
        return None;
    }
    let best = (1..=length - min_overlap)
        .map(|shift| (score(shift), shift))
        .max_by_key(|&(matches, shift)| (matches, std::cmp::Reverse(shift)))?;
    if best.0 >= 28 && best.0 >= stationary + 5 {
        // Accept enough distinctive evidence to avoid repeating blank or tiled content.
        let overlap = &after[..length - best.1];
        let reference = &overlap[overlap.len() / 2];
        if overlap
            .iter()
            .filter(|line| !line_matches(line, reference))
            .count()
            >= 4
        {
            return Some(best.1);
        }
    }
    None
}

struct Stitch {
    axis: Axis,
    base: Img,
    previous: Vec<[u32; 16]>,
    patches: Vec<Img>,
    extent: usize,
}

enum Update {
    New,
    Same,
    Full,
}

impl Stitch {
    fn new(frame: Img, axis: Axis) -> Self {
        let extent = axis.dimensions(&frame).0;
        Self {
            axis,
            previous: fingerprints(&frame, axis),
            base: frame,
            patches: Vec::new(),
            extent,
        }
    }

    fn push(&mut self, frame: Img) -> Update {
        if (frame.w, frame.h) != (self.base.w, self.base.h) {
            return Update::Same;
        }
        let current = fingerprints(&frame, self.axis);
        let Some(delta) = find_shift(&self.previous, &current) else {
            return Update::Same;
        };
        let (length, across) = self.axis.dimensions(&frame);
        if (self.extent + delta) * across > LIMIT_PIXELS || self.extent + delta > 16_384 {
            return Update::Full;
        }
        let remaining = (length - delta) as i32;
        let rect = match self.axis {
            Axis::Vertical => RECT {
                left: 0,
                top: remaining,
                right: frame.w,
                bottom: frame.h,
            },
            Axis::Horizontal => RECT {
                left: remaining,
                top: 0,
                right: frame.w,
                bottom: frame.h,
            },
        };
        self.extent += delta;
        self.previous = current;
        self.patches.push(crop(&frame, rect));
        Update::New
    }

    fn finish(mut self) -> Img {
        match self.axis {
            Axis::Vertical => {
                self.base
                    .px
                    .reserve(self.extent * self.base.w as usize * 4 - self.base.px.len());
                for patch in self.patches {
                    self.base.px.extend(patch.px);
                }
                self.base.h = self.extent as i32;
                self.base
            }
            Axis::Horizontal => {
                let mut pixels = Vec::with_capacity(self.extent * self.base.h as usize * 4);
                for y in 0..self.base.h as usize {
                    for piece in std::iter::once(&self.base).chain(self.patches.iter()) {
                        let stride = piece.w as usize * 4;
                        pixels.extend_from_slice(&piece.px[y * stride..(y + 1) * stride]);
                    }
                }
                Img {
                    w: self.extent as i32,
                    h: self.base.h,
                    px: pixels,
                    alpha: false,
                }
            }
        }
    }
}

fn frame(rect: RECT, hdr: Option<&crate::hdr_capture::SnapshotWorker>) -> Option<Img> {
    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
    if width <= 0 || height <= 0 || width as usize * height as usize > LIMIT_PIXELS {
        return None;
    }
    unsafe {
        let src = GetDC(None);
        let dst = CreateCompatibleDC(src);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let pixels =
            if let Ok(bitmap) = CreateDIBSection(src, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                let previous = SelectObject(dst, bitmap);
                let captured = BitBlt(
                    dst,
                    0,
                    0,
                    width,
                    height,
                    src,
                    rect.left,
                    rect.top,
                    SRCCOPY | CAPTUREBLT,
                )
                .is_ok();
                let _ = GdiFlush();
                let pixels = (captured && !bits.is_null()).then(|| {
                    let mut pixels = std::slice::from_raw_parts(
                        bits.cast::<u8>(),
                        width as usize * height as usize * 4,
                    )
                    .to_vec();
                    for a in pixels[3..].iter_mut().step_by(4) {
                        *a = 255;
                    }
                    pixels
                });
                SelectObject(dst, previous);
                let _ = DeleteObject(bitmap);
                pixels
            } else {
                None
            };
        let _ = DeleteDC(dst);
        ReleaseDC(None, src);
        let mut px = pixels?;
        if let Some(hdr) = hdr { hdr.patch(&mut px); }
        Some(Img { w: width, h: height, px, alpha: false })
    }
}

struct Active {
    hwnd: HWND,
    label: HWND,
    rect: RECT,
    monitor: Mon,
    clip: bool,
    stitch: Stitch,
    first_window: HWND,
    hdr: Option<crate::hdr_capture::SnapshotWorker>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
}

pub(super) fn active() -> bool {
    ACTIVE.with(|state| state.borrow().is_some())
}

fn message(no_overlap: bool) {
    let label = if no_overlap {
        localized(
            "Role a área selecionada lentamente, mantendo parte do conteúdo anterior visível.",
            "Scroll the selected area slowly, keeping some of the previous content in view.",
            "Faites défiler lentement la zone en gardant une partie du contenu précédent visible.",
        )
    } else {
        localized(
            "Selecione uma área menor e deixe espaço na tela para os controles.",
            "Select a smaller area and leave space on screen for the controls.",
            "Sélectionnez une zone plus petite et laissez de la place à l’écran pour les commandes.",
        )
    };
    app2d::message_box(
        &label,
        &localized(
            "Captura de rolagem",
            "Scrolling Capture",
            "Capture défilante",
        ),
        MB_OK | MB_ICONINFORMATION,
    );
}

pub(super) fn close(save: bool) {
    if save
        && ACTIVE.with(|state| {
            state
                .borrow()
                .as_ref()
                .is_some_and(|session| session.stitch.patches.is_empty())
        })
    {
        message(true);
        return;
    }
    let result = ACTIVE.with(|state| state.borrow_mut().take());
    if let Some(result) = result {
        unsafe {
            let _ = DestroyWindow(result.hwnd);
        }
        if save {
            let axis = result.stitch.axis;
            let retake = if axis == Axis::Vertical {
                SCROLL_VERTICAL
            } else {
                SCROLL_HORIZONTAL
            };
            let image = result.stitch.finish();
            deliver(
                &mut [image],
                &[96.0 * result.monitor.sc],
                result.clip,
                &result.monitor,
                retake,
                window_pid(result.first_window),
            );
        }
    }
}

pub(super) fn start(rect: RECT, monitor: Mon, axis: Axis, clip: bool) {
    if active() {
        return;
    }
    let (length, width) = match axis {
        Axis::Vertical => (rect.bottom - rect.top, rect.right - rect.left),
        Axis::Horizontal => (rect.right - rect.left, rect.bottom - rect.top),
    };
    if length < 64 || width < 40 {
        return message(false);
    }
    unsafe {
        let _ = DwmFlush();
        let hdr = crate::hdr_capture::SnapshotWorker::new(rect);
        let Some(image) = frame(rect, hdr.as_ref()) else { return };
        let foreground = GetAncestor(WindowFromPoint(center(&rect)), GA_ROOT);
        let hi: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: hi,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as *mut c_void),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let Some((point, scale)) = control_position(rect, monitor) else {
            return message(false);
        };
        let px = |value| (value as f32 * scale).round() as i32;
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            CLASS,
            w!(""),
            WS_POPUP | WS_BORDER,
            point.x,
            point.y,
            px(374),
            px(74),
            None,
            None,
            hi,
            None,
        ) else {
            return;
        };
        let instruction = if axis == Axis::Vertical {
            localized(
                "Role para baixo devagar",
                "Scroll down slowly",
                "Faites défiler lentement vers le bas",
            )
        } else {
            localized(
                "Role para a direita devagar",
                "Scroll right slowly",
                "Faites défiler lentement vers la droite",
            )
        };
        let child = |class: PCWSTR, text: &str, x, y, w, h, id, style| {
            let wide = wz(text);
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                pc(&wide),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                px(x),
                px(y),
                px(w),
                px(h),
                hwnd,
                HMENU(id as usize as *mut c_void),
                hi,
                None,
            )
            .unwrap_or_default()
        };
        let label = child(w!("STATIC"), &instruction, 15, 11, 340, 23, 0, 0);
        let save = child(
            w!("BUTTON"),
            &localized("Salvar captura", "Save capture", "Enregistrer"),
            231,
            38,
            125,
            25,
            100,
            BS_PUSHBUTTON as u32,
        );
        let cancel = child(
            w!("BUTTON"),
            &localized("Cancelar", "Cancel", "Annuler"),
            121,
            38,
            100,
            25,
            101,
            BS_PUSHBUTTON as u32,
        );
        let font = app2d::gdi_font(&app2d::family(), -px(12), FW_NORMAL, CLEARTYPE_QUALITY);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, font.0 as isize);
        for child in [label, save, cancel] {
            SendMessageW(child, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(0));
        }
        let stitch = Stitch::new(image, axis);
        ACTIVE.with(|state| {
            *state.borrow_mut() = Some(Active {
                hwnd,
                label,
                rect,
                monitor,
                clip,
                stitch,
                first_window: foreground,
                hdr,
            })
        });
        let _ = SetTimer(hwnd, POLL, 120, None);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

fn control_position(rect: RECT, anchor: Mon) -> Option<(POINT, f32)> {
    let screens = monitors();
    for monitor in std::iter::once(&anchor).chain(screens.iter().filter(|m| m.h != anchor.h)) {
        let work = monitor.work;
        let w = (374.0 * monitor.sc).round() as i32;
        let h = (74.0 * monitor.sc).round() as i32;
        if work.right - work.left < w || work.bottom - work.top < h {
            continue;
        }
        let x = rect.left.clamp(work.left, work.right - w);
        let y = rect.top.clamp(work.top, work.bottom - h);
        let candidates = [
            POINT {
                x,
                y: rect.bottom + 5,
            },
            POINT {
                x,
                y: rect.top - h - 5,
            },
            POINT {
                x: rect.right + 5,
                y,
            },
            POINT {
                x: rect.left - w - 5,
                y,
            },
            POINT {
                x: work.left,
                y: work.top,
            },
            POINT {
                x: work.right - w,
                y: work.bottom - h,
            },
        ];
        for point in candidates {
            let right = point.x + w;
            let bottom = point.y + h;
            let inside = point.x >= work.left
                && point.y >= work.top
                && right <= work.right
                && bottom <= work.bottom;
            let outside = point.x >= rect.right
                || point.y >= rect.bottom
                || right <= rect.left
                || bottom <= rect.top;
            if inside && outside {
                return Some((point, monitor.sc));
            }
        }
    }
    None
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_COMMAND if wparam.0 & 0xFFFF == 100 => close(true),
        WM_COMMAND if wparam.0 & 0xFFFF == 101 => close(false),
        WM_CLOSE => close(false),
        WM_NCDESTROY => {
            let font = HFONT(SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as _);
            let _ = DeleteObject(font);
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        WM_TIMER if wparam.0 == POLL => {
            ACTIVE.with(|state| {
                let mut state = state.borrow_mut();
                let Some(session) = state.as_mut() else {
                    return;
                };
                let current_window = GetAncestor(WindowFromPoint(center(&session.rect)), GA_ROOT);
                if current_window != session.first_window {
                    return;
                }
                let Some(image) = frame(session.rect, session.hdr.as_ref()) else {
                    return;
                };
                let text = match session.stitch.push(image) {
                    Update::Same => return,
                    Update::New => {
                        let rendered = session.stitch.extent;
                        let note = localized("Comprimento", "Captured length", "Longueur capturée");
                        format!("{note} {rendered} px")
                    }
                    Update::Full => {
                        let _ = KillTimer(hwnd, POLL);
                        localized(
                            "Limite atingido · salve a captura",
                            "Limit reached · save your capture",
                            "Limite atteinte · enregistrez la capture",
                        )
                    }
                };
                let text = wz(&text);
                let _ = SetWindowTextW(session.label, pc(&text));
            });
        }
        _ => return DefWindowProcW(hwnd, message, wparam, lparam),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn viewport(axis: Axis, start: usize, length: usize, across: usize) -> Img {
        let (w, h) = if axis == Axis::Vertical {
            (across, length)
        } else {
            (length, across)
        };
        let mut viewport = Img {
            w: w as i32,
            h: h as i32,
            px: vec![0; w * h * 4],
            alpha: false,
        };
        for s in 0..length {
            for c in 0..across {
                let line = (s + start) as u32;
                let pattern =
                    line.wrapping_mul(2_659_344_417).rotate_left(9) ^ (c as u32).wrapping_mul(131);
                let pixel = axis.pixel(w, s, c);
                viewport.px[pixel..pixel + 4].copy_from_slice(&[
                    pattern as u8,
                    (pattern >> 8) as u8,
                    (pattern >> 16) as u8,
                    255,
                ]);
            }
        }
        viewport
    }

    #[test]
    fn stitches_pixel_exact_vertical_and_horizontal_frames_without_duplicates() {
        for axis in [Axis::Vertical, Axis::Horizontal] {
            let mut stitched = Stitch::new(viewport(axis, 0, 260, 100), axis);
            assert!(matches!(
                stitched.push(viewport(axis, 0, 260, 100)),
                Update::Same
            ));
            assert!(matches!(
                stitched.push(viewport(axis, 44, 260, 100)),
                Update::New
            ));
            assert!(matches!(
                stitched.push(viewport(axis, 121, 260, 100)),
                Update::New
            ));
            let finished = stitched.finish();
            let expected = viewport(axis, 0, 381, 100);
            assert_eq!(axis.dimensions(&finished), axis.dimensions(&expected));
            assert_eq!(finished.px, expected.px);
        }
    }

    #[test]
    #[ignore = "opens a synthetic scrollable window on the interactive desktop"]
    fn samples_a_native_scrolling_window_in_both_directions() {
        use std::cell::Cell;
        std::thread_local! {
            static TEST_VIEW: Cell<(Axis, usize)> = const { Cell::new((Axis::Vertical, 0)) };
        }
        unsafe extern "system" fn test_window(
            hwnd: HWND,
            message: u32,
            wp: WPARAM,
            lp: LPARAM,
        ) -> LRESULT {
            match message {
                WM_VSCROLL | WM_HSCROLL => {
                    TEST_VIEW.with(|state| {
                        let (axis, from) = state.get();
                        state.set((axis, from + 46));
                    });
                    let _ = InvalidateRect(hwnd, None, false);
                    let _ = UpdateWindow(hwnd);
                }
                WM_PAINT => {
                    let mut paint = PAINTSTRUCT::default();
                    let dc = BeginPaint(hwnd, &mut paint);
                    let mut r = RECT::default();
                    let _ = GetClientRect(hwnd, &mut r);
                    let (axis, first) = TEST_VIEW.with(Cell::get);
                    let (width, height) = (r.right as usize, r.bottom as usize);
                    let (length, across) = if axis == Axis::Vertical {
                        (height, width)
                    } else {
                        (width, height)
                    };
                    let image = viewport(axis, first, length, across);
                    let bi = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: image.w,
                            biHeight: -image.h,
                            biPlanes: 1,
                            biBitCount: 32,
                            ..Default::default()
                        },
                        ..Default::default()
                    };
                    SetDIBitsToDevice(
                        dc,
                        0,
                        0,
                        width as u32,
                        height as u32,
                        0,
                        0,
                        0,
                        height as u32,
                        image.px.as_ptr().cast(),
                        &bi,
                        DIB_RGB_COLORS,
                    );
                    let _ = GdiFlush();
                    let _ = EndPaint(hwnd, &paint);
                }
                _ => return DefWindowProcW(hwnd, message, wp, lp),
            }
            LRESULT(0)
        }
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let class = w!("WacOSScrollFixture");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(test_window),
                hInstance: instance,
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let monitor = monitors()
                .into_iter()
                .find(|monitor| monitor.primary)
                .unwrap();
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class,
                w!("Synthetic scrolling"),
                WS_POPUP | WS_HSCROLL | WS_VSCROLL,
                monitor.work.left + 30,
                monitor.work.top + 30,
                300,
                240,
                None,
                None,
                instance,
                None,
            )
            .unwrap();
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .unwrap();
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client).unwrap();
            let mut point = POINT::default();
            assert!(ClientToScreen(hwnd, &mut point).as_bool());
            let rect = offset(client, point.x, point.y);
            for axis in [Axis::Vertical, Axis::Horizontal] {
                TEST_VIEW.with(|state| state.set((axis, 0)));
                let _ = InvalidateRect(hwnd, None, false);
                let _ = UpdateWindow(hwnd);
                let _ = DwmFlush();
                start(rect, monitor, axis, false);
                let badge =
                    ACTIVE.with(|state| state.borrow().as_ref().expect("scroll controls").hwnd);
                let command = if axis == Axis::Vertical {
                    WM_VSCROLL
                } else {
                    WM_HSCROLL
                };
                for expected in 1..=2 {
                    SendMessageW(hwnd, command, WPARAM(SB_LINEDOWN.0 as usize), LPARAM(0));
                    for _ in 0..20 {
                        let _ = DwmFlush();
                        SendMessageW(badge, WM_TIMER, WPARAM(POLL), LPARAM(0));
                        if ACTIVE
                            .with(|state| state.borrow().as_ref().unwrap().stitch.patches.len())
                            == expected
                        {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(16));
                    }
                    assert_eq!(
                        ACTIVE.with(|state| state.borrow().as_ref().unwrap().stitch.patches.len()),
                        expected
                    );
                }
                let result = ACTIVE.with(|state| state.borrow_mut().take()).unwrap();
                DestroyWindow(result.hwnd).unwrap();
                let (length, across) = axis.dimensions(&result.stitch.base);
                assert_eq!(result.stitch.patches.len(), 2);
                let expected = viewport(axis, 0, length + 92, across);
                assert_eq!(result.stitch.finish().px, expected.px);
            }
            DestroyWindow(hwnd).unwrap();
            UnregisterClassW(class, instance).unwrap();
        }
    }
}
