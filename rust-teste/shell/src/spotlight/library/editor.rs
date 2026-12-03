use std::cell::RefCell;

use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use comum::windows::Win32::UI::HiDpi::*;
use comum::*;

use super::{upsert, Entry, Kind};
use crate::spotlight::{
    DefWindowProcW, HINSTANCE, HWND, LPARAM, LRESULT, PCWSTR, WNDCLASSW, WPARAM,
};
use comum::windows::core::w;
use comum::windows::Win32::Foundation::RECT;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use comum::windows::Win32::UI::WindowsAndMessaging::*;

const TITLE_FIELD: i32 = 101;
const KEY_FIELD: i32 = 102;
const VALUE_FIELD: i32 = 103;
const STATUS: i32 = 104;
const CLASS: PCWSTR = w!("WacOSSpotlightLibraryEditor");

thread_local! {
    static USER_EDIT: RefCell<Option<(Kind, Option<Entry>)>> = const { RefCell::new(None) };
}

pub(in crate::spotlight) fn show(position: RECT, dpi: u32, kind: Kind, old: Option<Entry>) {
    if USER_EDIT.with_borrow(Option::is_some) {
        return;
    }
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        RegisterClassW(&WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(window_proc),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as isize as *mut _),
            ..Default::default()
        });
        let px = |value: i32| (value * dpi.max(96) as i32) / 96;
        let style = WS_CAPTION | WS_SYSMENU;
        let ex = WS_EX_CONTROLPARENT | WS_EX_DLGMODALFRAME;
        let mut size = RECT {
            right: px(560),
            bottom: px(328),
            ..Default::default()
        };
        let _ = AdjustWindowRectExForDpi(&mut size, style, false, ex, dpi);
        let (width, height) = (size.right - size.left, size.bottom - size.top);
        let label = tr(match kind {
            Kind::Link => "Link rápido",
            Kind::Snippet => "Trecho de texto",
        });
        let Ok(window) = CreateWindowExW(
            ex,
            CLASS,
            pc(&wz(&label)),
            style,
            (position.left + position.right - width) / 2,
            position.top + px(42),
            width,
            height,
            None,
            None,
            instance,
            None,
        ) else {
            return;
        };
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        let _ = SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            metrics.cbSize,
            Some((&mut metrics as *mut NONCLIENTMETRICSW).cast()),
            0,
            dpi,
        );
        let font = CreateFontIndirectW(&metrics.lfMessageFont);
        let create = |class, text: &str, id: i32, style, extension, rect: [i32; 4]| {
            let [x, y, width, height] = rect.map(px);
            let control = CreateWindowExW(
                extension,
                class,
                pc(&wz(text)),
                WS_VISIBLE | WS_CHILD | style,
                x,
                y,
                width,
                height,
                window,
                HMENU(id as isize as *mut _),
                instance,
                None,
            )
            .unwrap_or_default();
            SendMessageW(control, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(0));
            control
        };
        let label = |text, x, y, width| {
            create(
                w!("STATIC"),
                &tr(text),
                0,
                WINDOW_STYLE(0),
                WINDOW_EX_STYLE(0),
                [x, y, width, 18],
            );
        };
        let single = WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32);
        label("Nome", 20, 14, 510);
        let title = create(
            w!("EDIT"),
            old.as_ref().map(|old| old.title.as_str()).unwrap_or(""),
            TITLE_FIELD,
            single,
            WS_EX_CLIENTEDGE,
            [20, 33, 520, 27],
        );
        label("Palavra-chave", 20, 73, 510);
        create(
            w!("EDIT"),
            old.as_ref().map(|old| old.key.as_str()).unwrap_or(""),
            KEY_FIELD,
            single,
            WS_EX_CLIENTEDGE,
            [20, 92, 520, 27],
        );
        label(
            if kind == Kind::Link {
                "Endereço do link"
            } else {
                "Texto para copiar"
            },
            20,
            132,
            510,
        );
        let (edit_style, edit_height) = if kind == Kind::Snippet {
            (
                WS_TABSTOP
                    | WS_VSCROLL
                    | WINDOW_STYLE(
                        ES_MULTILINE as u32 | ES_AUTOVSCROLL as u32 | ES_WANTRETURN as u32,
                    ),
                94,
            )
        } else {
            (single, 27)
        };
        create(
            w!("EDIT"),
            old.as_ref().map(|old| old.value.as_str()).unwrap_or(""),
            VALUE_FIELD,
            edit_style,
            WS_EX_CLIENTEDGE,
            [20, 151, 520, edit_height],
        );
        let tip = if kind == Kind::Link {
            tr("Use {query} para inserir o texto digitado após a palavra-chave.")
        } else {
            String::new()
        };
        create(
            w!("STATIC"),
            &tip,
            STATUS,
            WINDOW_STYLE(0),
            WINDOW_EX_STYLE(0),
            [20, 251, 520, 30],
        );
        create(
            w!("BUTTON"),
            &tr("Cancelar"),
            IDCANCEL.0,
            WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            [324, 288, 104, 30],
        );
        create(
            w!("BUTTON"),
            &tr("Salvar"),
            IDOK.0,
            WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            WINDOW_EX_STYLE(0),
            [436, 288, 104, 30],
        );
        USER_EDIT.with_borrow_mut(|state| *state = Some((kind, old)));
        let _ = ShowWindow(window, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(window);
        let _ = SetFocus(title);
        let mut message = MSG::default();
        while IsWindow(window).as_bool() {
            let result = GetMessageW(&mut message, None, 0, 0);
            if result.0 <= 0 {
                if result.0 == 0 {
                    PostQuitMessage(message.wParam.0 as i32);
                }
                break;
            }
            if !IsDialogMessageW(window, &message).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        USER_EDIT.with_borrow_mut(|state| *state = None);
        if IsWindow(window).as_bool() {
            let _ = DestroyWindow(window);
        }
        let _ = DeleteObject(font);
    }
}

unsafe fn field(window: HWND, id: i32) -> String {
    let control = GetDlgItem(window, id).unwrap_or_default();
    let len = GetWindowTextLengthW(control).clamp(0, 48_001) as usize;
    let mut buffer = vec![0; len + 1];
    let actual = GetWindowTextW(control, &mut buffer).max(0) as usize;
    String::from_utf16_lossy(&buffer[..actual])
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_COMMAND && (wparam.0 & 0xFFFF) as i32 == IDOK.0 {
        let active = USER_EDIT.with_borrow(Clone::clone);
        if let Some((kind, previous)) = active {
            let value = field(window, VALUE_FIELD);
            let entry = Entry {
                kind,
                key: field(window, KEY_FIELD).trim().to_ascii_lowercase(),
                title: field(window, TITLE_FIELD).trim().to_string(),
                value: if kind == Kind::Link {
                    value.trim().to_string()
                } else {
                    value
                },
            };
            match upsert(entry, previous.as_ref()) {
                Ok(()) => {
                    let _ = DestroyWindow(window);
                }
                Err(message) => {
                    if let Ok(status) = GetDlgItem(window, STATUS) {
                        let _ = SetWindowTextW(status, pc(&wz(&tr(message))));
                    }
                }
            }
        }
        return LRESULT(0);
    }
    if message == WM_CLOSE || message == WM_COMMAND && (wparam.0 & 0xFFFF) as i32 == IDCANCEL.0 {
        let _ = DestroyWindow(window);
        return LRESULT(0);
    }
    DefWindowProcW(window, message, wparam, lparam)
}
