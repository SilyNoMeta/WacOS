use std::cell::Cell;
use std::ffi::c_void;

use comum::app2d::{colorref, dark};
use comum::capture_paint::{self, CENTER, LEFT};
use comum::rf;
use comum::windows::core::{w, PCWSTR};
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_NORMAL as NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD as SEMIBOLD,
};
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use comum::windows::Win32::UI::Controls::*;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::{pc, wz};

const CLASS: PCWSTR = w!("WacOSCapturePopover");
const IMAGE: usize = 1;
const VIDEO: usize = 2;
const FIRST_TARGET: usize = 3;
const HISTORY: usize = 6;
const SETTINGS: usize = 7;
const MORE: usize = 8;

struct Popup {
    scale: f32,
    point: i32,
    above: bool,
    dark: bool,
    shortcuts: [Vec<String>; 6],
    video: Cell<bool>,
    result: Cell<i32>,
}

fn label(pt: &str, en: &str, fr: &str) -> String {
    if comum::idioma::current() == comum::idioma::FR {
        fr.to_owned()
    } else {
        comum::idioma::tr_pick(pt, en)
    }
}

impl Popup {
    fn px(&self, value: i32) -> i32 {
        (value as f32 * self.scale).round() as i32
    }

    fn color(&self, light: [u8; 3], dark: [u8; 3]) -> COLORREF {
        let [r, g, b] = if self.dark { dark } else { light };
        colorref(r, g, b)
    }

    fn background(&self) -> COLORREF {
        self.color([248, 248, 252], [37, 37, 42])
    }
    fn foreground(&self) -> COLORREF {
        self.color([26, 27, 33], [244, 244, 248])
    }

    fn name(&self, id: usize) -> String {
        match id {
            IMAGE => label("Imagem", "Image", "Image"),
            VIDEO => label("Vídeo", "Video", "Vidéo"),
            3 => label("Tela", "Screen", "Écran"),
            4 => label("Janela", "Window", "Fenêtre"),
            5 => label("Região", "Area", "Zone"),
            HISTORY => label("Histórico", "History", "Historique"),
            SETTINGS => label("Ajustes", "Settings", "Réglages"),
            _ => label("Mais opções", "More options", "Plus d’options"),
        }
    }

    fn accessible_name(&self, id: usize) -> String {
        let name = self.name(id);
        if (FIRST_TARGET..HISTORY).contains(&id) {
            let keys = &self.shortcuts[id - FIRST_TARGET + if self.video.get() { 3 } else { 0 }];
            if !keys.is_empty() {
                return format!("{name}, {}", keys.join(" + "));
            }
        }
        name
    }

    fn draw_panel(&self, dc: HDC, bounds: RECT) {
        capture_paint::draw(dc, bounds, self.scale, |paint| {
            paint.clear(self.background());
            let top = if self.above { 0.0 } else { 9.0 };
            let title = label("Captura", "Capture", "Capture");
            paint.label(
                &title,
                rf(21.0, top + 8.0, 293.0, top + 40.0),
                21.0,
                SEMIBOLD,
                self.foreground(),
                LEFT,
            );
            let line = self.color([220, 221, 229], [64, 65, 73]);
            for y in [141.0, 189.0, 240.0] {
                paint.line((21.0, top + y + 0.5), (299.0, top + y + 0.5), line, 0.8);
            }
        });
    }

    fn draw_control(&self, item: &DRAWITEMSTRUCT) {
        let id = item.CtlID as usize;
        let segmented = id == IMAGE || id == VIDEO;
        let selected = segmented && self.video.get() == (id == VIDEO);
        let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
        let focused =
            item.itemState.0 & ODS_FOCUS.0 != 0 && item.itemState.0 & ODS_NOFOCUSRECT.0 == 0;
        let accent = self.color([24, 103, 229], [27, 106, 231]);
        let tint = self.color([236, 237, 244], [51, 52, 59]);
        let ink = if selected {
            colorref(255, 255, 255)
        } else {
            self.foreground()
        };
        capture_paint::draw(item.hDC, item.rcItem, self.scale, |paint| {
            let (width, height) = (paint.width, paint.height);
            paint.clear(self.background());
            let bounds = rf(0.0, 0.0, width, height);
            if segmented || pressed || focused {
                paint.box_fill(bounds, 9.0, if selected { accent } else { tint });
            }
            let name = self.name(id);
            if segmented {
                paint.label(&name, bounds, 15.0, NORMAL, ink, CENTER);
            } else if (FIRST_TARGET..HISTORY).contains(&id) {
                paint.target_icon(id - FIRST_TARGET, 19.0, height / 2.0, ink, 1.0);
                let keys =
                    &self.shortcuts[id - FIRST_TARGET + if self.video.get() { 3 } else { 0 }];
                let mut end = width - 2.0;
                for value in keys.iter().rev() {
                    let key_width = (paint.label_width(value, 12.0) + 12.0)
                        .clamp(24.0, (end - 114.0).max(24.0));
                    let cap = rf(end - key_width, 10.0, end, height - 10.0);
                    paint.box_fill(cap, 6.0, tint);
                    paint.frame(cap, 6.0, self.color([211, 214, 225], [76, 80, 90]), 0.8);
                    paint.label(value, cap, 12.0, NORMAL, ink, CENTER);
                    end = cap.left - 4.0;
                }
                paint.label(
                    &name,
                    rf(48.0, 0.0, end.max(49.0), height),
                    16.0,
                    NORMAL,
                    ink,
                    LEFT,
                );
            } else if id == MORE {
                paint.label("⋯", bounds, 22.0, NORMAL, ink, CENTER);
            } else {
                if id == HISTORY {
                    paint.target_icon(3, 10.0, height / 2.0, ink, 1.0);
                } else {
                    paint.icon("\u{e713}", rf(0.0, 0.0, 22.0, height), 16.0, ink);
                }
                paint.label(&name, rf(26.0, 0.0, width, height), 14.0, NORMAL, ink, LEFT);
            }
            if focused {
                let edge = if selected {
                    self.color([172, 207, 255], [155, 198, 250])
                } else {
                    accent
                };
                paint.frame(rf(1.0, 1.0, width - 1.0, height - 1.0), 8.0, edge, 1.15);
            }
        });
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if message == WM_NCCREATE {
        let create = &*(lp.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
    }
    let Some(state) = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Popup).as_ref() else {
        return DefWindowProcW(hwnd, message, wp, lp);
    };
    match message {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut paint);
            let mut bounds = RECT::default();
            let _ = GetClientRect(hwnd, &mut bounds);
            state.draw_panel(dc, bounds);
            let _ = EndPaint(hwnd, &paint);
        }
        WM_PRINT | WM_PRINTCLIENT => {
            let dc = HDC(wp.0 as *mut _);
            let mut bounds = RECT::default();
            let _ = GetClientRect(hwnd, &mut bounds);
            state.draw_panel(dc, bounds);
            for id in IMAGE..=MORE {
                let Ok(button) = GetDlgItem(hwnd, id as i32) else {
                    continue;
                };
                let mut rect = RECT::default();
                if GetWindowRect(button, &mut rect).is_err() {
                    continue;
                }
                let mut points = [
                    POINT {
                        x: rect.left,
                        y: rect.top,
                    },
                    POINT {
                        x: rect.right,
                        y: rect.bottom,
                    },
                ];
                MapWindowPoints(None, hwnd, &mut points);
                state.draw_control(&DRAWITEMSTRUCT {
                    CtlID: id as u32,
                    hwndItem: button,
                    hDC: dc,
                    rcItem: RECT {
                        left: points[0].x,
                        top: points[0].y,
                        right: points[1].x,
                        bottom: points[1].y,
                    },
                    ..Default::default()
                });
            }
            return LRESULT(1);
        }
        WM_DRAWITEM => {
            state.draw_control(&*(lp.0 as *const DRAWITEMSTRUCT));
            return LRESULT(1);
        }
        WM_COMMAND => {
            let id = wp.0 & 0xffff;
            match id {
                IMAGE | VIDEO => {
                    state.video.set(id == VIDEO);
                    for control in IMAGE..HISTORY {
                        if let Ok(button) = GetDlgItem(hwnd, control as i32) {
                            let _ =
                                SetWindowTextW(button, pc(&wz(&state.accessible_name(control))));
                            let _ = InvalidateRect(button, None, false);
                        }
                    }
                }
                FIRST_TARGET..=5 => {
                    let result = id as i32 - 2;
                    state.result.set(if state.video.get() {
                        [4, 14, 5][result as usize - 1]
                    } else {
                        result
                    });
                    let _ = DestroyWindow(hwnd);
                }
                HISTORY | SETTINGS | MORE => {
                    state
                        .result
                        .set(if id == MORE { -1 } else { id as i32 + 1 });
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
        }
        WM_ACTIVATE if wp.0 & 0xffff == WA_INACTIVE as usize => {
            let _ = DestroyWindow(hwnd);
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
        }
        _ => return DefWindowProcW(hwnd, message, wp, lp),
    }
    LRESULT(0)
}

pub(super) fn show(owner: HWND, anchor: POINT, scale: f32, above: bool, video: &mut bool) -> i32 {
    show_with(owner, anchor, scale, above, dark(), video)
}

fn show_with(
    owner: HWND,
    anchor: POINT,
    scale: f32,
    above: bool,
    dark: bool,
    video: &mut bool,
) -> i32 {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        RegisterClassW(&WNDCLASSW {
            style: WNDCLASS_STYLES(CS_DROPSHADOW.0),
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        });
        let monitor = MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return 0;
        }
        let px = |value: i32| (value as f32 * scale).round() as i32;
        let (width, height) = (px(320), px(291));
        let x = (anchor.x - width / 2).clamp(
            info.rcMonitor.left,
            (info.rcMonitor.right - width).max(info.rcMonitor.left),
        );
        let y = if above { anchor.y - height } else { anchor.y };
        let state = Popup {
            scale,
            point: (anchor.x - x).clamp(px(20), width - px(20)),
            above,
            dark,
            shortcuts: comum::capture_shortcuts::primary_labels(),
            video: Cell::new(*video),
            result: Cell::new(0),
        };
        let result = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_CONTROLPARENT,
            CLASS,
            pc(&wz(&label("Captura", "Capture", "Capture"))),
            WS_POPUP,
            x,
            y,
            width,
            height,
            owner,
            None,
            instance,
            Some((&state as *const Popup).cast()),
        );
        if let Ok(hwnd) = result {
            let notch = px(9);
            let (top, bottom, base, tip) = if above {
                (0, height - notch, height - notch - 1, height)
            } else {
                (notch, height, notch + 1, 0)
            };
            let region = CreateRoundRectRgn(0, top, width, bottom, px(26), px(26));
            let triangle = CreatePolygonRgn(
                &[
                    POINT {
                        x: state.point - notch,
                        y: base,
                    },
                    POINT {
                        x: state.point,
                        y: tip,
                    },
                    POINT {
                        x: state.point + notch,
                        y: base,
                    },
                ],
                WINDING,
            );
            CombineRgn(region, region, triangle, RGN_OR);
            let _ = DeleteObject(triangle);
            if SetWindowRgn(hwnd, region, true) == 0 {
                let _ = DeleteObject(region);
            }
            let mut first = HWND::default();
            for (id, x, y, width, height) in [
                (IMAGE, 21, 47, 139, 34),
                (VIDEO, 160, 47, 139, 34),
                (3, 21, 95, 278, 46),
                (4, 21, 143, 278, 46),
                (5, 21, 191, 278, 46),
                (HISTORY, 21, 245, 114, 30),
                (SETTINGS, 141, 245, 117, 30),
                (MORE, 266, 245, 33, 30),
            ] {
                let y = y + if above { 0 } else { 9 };
                if let Ok(button) = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("BUTTON"),
                    pc(&wz(&state.accessible_name(id))),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                    px(x),
                    px(y),
                    px(width),
                    px(height),
                    hwnd,
                    HMENU(id as *mut c_void),
                    instance,
                    None,
                ) {
                    if id == IMAGE {
                        first = button;
                    }
                }
            }
            #[cfg(test)]
            let fixture = tests::run_fixture(hwnd);
            #[cfg(not(test))]
            let fixture = false;
            if !fixture {
                let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(first);
            }
            let mut message = MSG::default();
            while IsWindow(hwnd).as_bool() {
                let received = GetMessageW(&mut message, None, 0, 0).0;
                if received <= 0 {
                    if received == 0 {
                        PostQuitMessage(message.wParam.0 as i32);
                    }
                    break;
                }
                if message.message == WM_KEYDOWN && message.wParam.0 == VK_ESCAPE.0 as usize {
                    break;
                }
                if matches!(
                    message.message,
                    WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_NCLBUTTONDOWN
                ) && message.hwnd != hwnd
                    && !IsChild(hwnd, message.hwnd).as_bool()
                {
                    let _ = PostMessageW(
                        message.hwnd,
                        message.message,
                        message.wParam,
                        message.lParam,
                    );
                    break;
                }
                if !IsDialogMessageW(hwnd, &message).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            if IsWindow(hwnd).as_bool() {
                let _ = DestroyWindow(hwnd);
            }
        }
        *video = state.video.get();
        state.result.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use comum::windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
    };
    use std::path::PathBuf;

    thread_local! {
        static FIXTURE: Cell<Option<&'static str>> = const { Cell::new(None) };
    }

    unsafe fn save_fixture(hwnd: HWND, path: PathBuf) {
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect).unwrap();
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        let memory = CreateCompatibleDC(None);
        let mut bits = std::ptr::null_mut();
        let image = CreateDIBSection(
            memory,
            &BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            },
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )
        .unwrap();
        let old = SelectObject(memory, image);
        assert_eq!(
            SendMessageW(hwnd, WM_PRINT, WPARAM(memory.0 as usize), LPARAM(0)).0,
            1
        );
        let region = CreateRectRgn(0, 0, 0, 0);
        GetWindowRgn(hwnd, region);
        let px =
            std::slice::from_raw_parts_mut(bits.cast::<u8>(), width as usize * height as usize * 4);
        assert!(
            px.chunks_exact(4)
                .filter(|pixel| pixel[..3] != [0, 0, 0])
                .count()
                > (width * height / 2) as usize
        );
        for (index, pixel) in px.chunks_exact_mut(4).enumerate() {
            if PtInRegion(region, index as i32 % width, index as i32 / width).as_bool() {
                pixel[3] = 255;
            } else {
                pixel.fill(0);
            }
        }
        assert!(crate::apps::save_png(
            &path.to_string_lossy(),
            width as u32,
            height as u32,
            px
        ));
        let _ = DeleteObject(region);
        SelectObject(memory, old);
        let _ = DeleteObject(image);
        let _ = DeleteDC(memory);
    }

    pub(super) unsafe fn run_fixture(hwnd: HWND) -> bool {
        let Some(theme) = FIXTURE.take() else {
            return false;
        };
        let row = GetDlgItem(hwnd, 4).unwrap();
        let mut before = RECT::default();
        GetWindowRect(row, &mut before).unwrap();
        let output = std::env::var_os("WACOS_CAPTURE_VISUAL_OUTPUT").map(PathBuf::from);
        if let Some(output) = &output {
            save_fixture(hwnd, output.join(format!("capture-menu-image-{theme}.png")));
        }
        SendMessageW(hwnd, WM_COMMAND, WPARAM(VIDEO), LPARAM(0));
        let mut after = RECT::default();
        GetWindowRect(row, &mut after).unwrap();
        assert_eq!(before, after);
        if let Some(output) = output {
            save_fixture(hwnd, output.join(format!("capture-menu-video-{theme}.png")));
        }
        SendMessageW(hwnd, WM_COMMAND, WPARAM(4), LPARAM(0));
        true
    }

    #[test]
    fn camera_popover_preserves_row_geometry_across_modes() {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            comum::idioma::set(comum::idioma::FR);
            for (scale, dark, theme) in [
                (1.0, false, "clair"),
                (1.0, true, "sombre"),
                (2.0, false, "clair-200"),
                (2.0, true, "sombre-200"),
            ] {
                FIXTURE.set(Some(theme));
                let mut video = false;
                let result = show_with(
                    HWND::default(),
                    POINT { x: 1000, y: 30 },
                    scale,
                    false,
                    dark,
                    &mut video,
                );
                assert!(video);
                assert_eq!(result, 14);
            }
            capture_paint::release_resources();
            CoUninitialize();
        }
    }
}
