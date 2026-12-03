use comum::app2d::colorref;
use comum::capture_paint;
use comum::rf;
use comum::windows::core::w;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Gdi::ScreenToClient;
use comum::windows::Win32::UI::Controls::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::{pc, wz};
use std::ffi::c_void;

pub(super) const HEIGHT: f32 = 46.0;
const FIRST: i32 = 180;

pub(super) unsafe fn create(hwnd: HWND, instance: HINSTANCE, scale: f32) {
    for (index, label) in ["Fechar", "Minimizar", "Maximizar"].into_iter().enumerate() {
        let _ = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            pc(&wz(&comum::idioma::tr(label))),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
            0,
            0,
            0,
            0,
            hwnd,
            HMENU((FIRST + index as i32) as *mut c_void),
            instance,
            None,
        );
    }
    place(hwnd, scale);
}

pub(super) unsafe fn place(hwnd: HWND, scale: f32) {
    let px = |value: i32| (value as f32 * scale).round() as i32;
    for index in 0..3 {
        if let Ok(button) = GetDlgItem(hwnd, FIRST + index) {
            let _ = SetWindowPos(
                button,
                None,
                px(10 + 22 * index),
                px(12),
                px(22),
                px(22),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

pub(super) unsafe fn draw(item: &DRAWITEMSTRUCT, background: COLORREF) -> bool {
    let index = item.CtlID as i32 - FIRST;
    let Some(color) = [(255, 91, 82), (242, 182, 38), (49, 184, 75)].get(index as usize) else {
        return false;
    };
    capture_paint::draw(item.hDC, item.rcItem, 1.0, |paint| {
        paint.clear(background);
        let center = paint.width / 2.0;
        let middle = paint.height / 2.0;
        paint.ellipse(
            center,
            middle,
            paint.width * 0.32,
            colorref(color.0, color.1, color.2),
            None,
        );
        if item.itemState.0 & ODS_FOCUS.0 != 0 && item.itemState.0 & ODS_NOFOCUSRECT.0 == 0 {
            paint.frame(
                rf(1.0, 1.0, paint.width - 1.0, paint.height - 1.0),
                5.0,
                colorref(63, 135, 233),
                1.0,
            );
        }
    });
    true
}

pub(super) unsafe fn command(hwnd: HWND, param: WPARAM) -> bool {
    match (param.0 & 0xFFFF) as i32 - FIRST {
        0 => {
            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        1 => {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
        }
        2 => {
            let _ = ShowWindow(
                hwnd,
                if IsZoomed(hwnd).as_bool() {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                },
            );
        }
        _ => return false,
    }
    true
}

pub(super) unsafe fn nccalc(hwnd: HWND, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Keep the side and bottom resize borders, and let the custom title bar occupy the caption.
    let top = if wp.0 == 0 {
        (*(lp.0 as *const RECT)).top
    } else {
        (*(lp.0 as *const NCCALCSIZE_PARAMS)).rgrc[0].top
    };
    let result = DefWindowProcW(hwnd, WM_NCCALCSIZE, wp, lp);
    let rect = if wp.0 == 0 {
        &mut *(lp.0 as *mut RECT)
    } else {
        &mut (*(lp.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0]
    };
    rect.top = top
        + if IsZoomed(hwnd).as_bool() {
            GetSystemMetrics(SM_CYSIZEFRAME)
        } else {
            1
        };
    result
}

pub(super) unsafe fn hit(
    hwnd: HWND,
    wp: WPARAM,
    lp: LPARAM,
    scale: f32,
    title_limit: f32,
) -> LRESULT {
    let native = DefWindowProcW(hwnd, WM_NCHITTEST, wp, lp);
    if matches!(
        native.0 as u32,
        HTLEFT
            | HTRIGHT
            | HTBOTTOM
            | HTBOTTOMLEFT
            | HTBOTTOMRIGHT
            | HTTOP
            | HTTOPLEFT
            | HTTOPRIGHT
            | HTVSCROLL
    ) {
        return native;
    }
    let mut point = POINT {
        x: comum::get_x_lparam(lp),
        y: comum::get_y_lparam(lp),
    };
    let _ = ScreenToClient(hwnd, &mut point);
    let x = point.x as f32 / scale;
    let y = point.y as f32 / scale;
    if (0.0..HEIGHT).contains(&y) && x < title_limit {
        if (10.0..76.0).contains(&x) && (12.0..34.0).contains(&y) {
            return LRESULT(HTCLIENT as isize);
        }
        return LRESULT(HTCAPTION as isize);
    }
    LRESULT(HTCLIENT as isize)
}
