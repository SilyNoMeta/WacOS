//! Janela de configuração dos atalhos globais da Captura.

use std::cell::Cell;
use std::ffi::c_void;

use comum::idioma::tr;
use comum::windows::core::{w, PCWSTR};
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Dwm::*;
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use comum::windows::Win32::UI::Accessibility::NotifyWinEvent;
use comum::windows::Win32::UI::Controls::*;
use comum::windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, SystemParametersInfoForDpi};
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::{pc, wz};

use crate::hotkeys::{self, Action, Chord};

const CLASS: PCWSTR = w!("WacOSCaptureShortcuts");
const TITLE: &str = "Atalhos de captura";
const CHANGE: &str = "&Alterar…";
const CANCEL: &str = "&Cancelar";
const HELP: &str = "Selecione uma ação para alterar ou limpar o atalho.";
const LIST: usize = 101;
const EDIT: usize = 102;
const CLEAR: usize = 103;
const RESET: usize = 104;
const CLOSE: usize = 105;
const STATUS: usize = 106;
const KEY_CAPTURED: u32 = WM_APP + 1;

#[derive(Clone, Copy)]
struct Controls {
    window: HWND,
    list: HWND,
    status: HWND,
    edit: HWND,
    font: HFONT,
    background: HBRUSH,
    colors: Colors,
}

#[derive(Clone, Copy)]
struct Colors {
    background: COLORREF,
    list: COLORREF,
    text: COLORREF,
    button: COLORREF,
    border: COLORREF,
}

fn colors(dark: bool) -> Colors {
    let rgb = comum::app2d::colorref;
    if dark {
        Colors {
            background: rgb(30, 30, 33),
            list: rgb(38, 38, 41),
            text: rgb(242, 242, 247),
            button: rgb(55, 55, 59),
            border: rgb(86, 86, 91),
        }
    } else {
        Colors {
            background: rgb(247, 247, 249),
            list: rgb(255, 255, 255),
            text: rgb(29, 29, 31),
            button: rgb(255, 255, 255),
            border: rgb(191, 191, 197),
        }
    }
}

#[derive(Clone, Copy)]
struct Capture {
    action: Action,
    hook: HHOOK,
    pressed: Option<(VIRTUAL_KEY, HOT_KEY_MODIFIERS)>,
}

thread_local! {
    static UI: Cell<Option<Controls>> = const { Cell::new(None) };
    static CAPTURE: Cell<Option<Capture>> = const { Cell::new(None) };
}

pub fn show() {
    unsafe {
        if let Some(ui) = UI.get() {
            let _ = ShowWindow(ui.window, SW_RESTORE);
            let _ = SetForegroundWindow(ui.window);
            return;
        }

        let instance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as isize as *mut c_void),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let monitors = super::monitors();
        let Some(monitor) = monitors
            .iter()
            .find(|monitor| super::in_rc(&monitor.rc, cursor))
            .or(monitors.first())
        else {
            return;
        };
        let style = WS_CAPTION | WS_SYSMENU;
        let ex = WS_EX_CONTROLPARENT | WS_EX_DLGMODALFRAME;
        let work = monitor.work;
        // Preserve os controles em telas cujo espaço útil é menor que o tamanho preferido.
        let scale = monitor
            .sc
            .min((work.right - work.left) as f32 / 666.0)
            .min((work.bottom - work.top) as f32 / 450.0);
        let px = |dip: i32| (dip as f32 * scale).round() as i32;
        let mut outer = RECT {
            left: 0,
            top: 0,
            right: px(640),
            bottom: px(402),
        };
        let dpi = (monitor.sc * 96.0).round() as u32;
        let _ = AdjustWindowRectExForDpi(&mut outer, style, false, ex, dpi);
        let width = outer.right - outer.left;
        let height = outer.bottom - outer.top;
        let title = wz(&tr(TITLE));
        let Ok(window) = CreateWindowExW(
            ex,
            CLASS,
            pc(&title),
            style,
            (work.left + work.right - width) / 2,
            (work.top + work.bottom - height) / 2,
            width,
            height,
            None,
            None,
            instance,
            None,
        ) else {
            return;
        };
        let dark = comum::app2d::dark();
        let shade = colors(dark);
        let background = CreateSolidBrush(shade.background);
        let set_frame = |attribute, color: COLORREF| {
            let _ = DwmSetWindowAttribute(window, attribute, (&color as *const COLORREF).cast(), 4);
        };
        let dark_value = i32::from(dark);
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark_value as *const i32).cast(),
            4,
        );
        set_frame(DWMWA_CAPTION_COLOR, shade.background);
        set_frame(DWMWA_TEXT_COLOR, shade.text);
        set_frame(DWMWA_BORDER_COLOR, shade.border);
        let classes = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES,
        };
        let _ = InitCommonControlsEx(&classes);

        let mut metrics = NONCLIENTMETRICSW {
            cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        let _ = SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            metrics.cbSize,
            Some(&mut metrics as *mut _ as *mut c_void),
            0,
            (scale * 96.0).round() as u32,
        );
        let font = CreateFontIndirectW(&metrics.lfMessageFont);
        let child = |class, text: &str, styles, ex, id, rect: [i32; 4]| {
            let text = wz(&tr(text));
            let [x, y, width, height] = rect.map(px);
            let control = CreateWindowExW(
                ex,
                class,
                pc(&text),
                WS_CHILD | WS_VISIBLE | styles,
                x,
                y,
                width,
                height,
                window,
                HMENU(id as *mut c_void),
                instance,
                None,
            )
            .unwrap_or_default();
            SendMessageW(control, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(0));
            control
        };
        child(
            w!("STATIC"),
            "Ações e atalhos globais",
            WINDOW_STYLE(0),
            WINDOW_EX_STYLE(0),
            0usize,
            [24, 21, 592, 21],
        );
        let list = child(
            WC_LISTVIEWW,
            "",
            WS_TABSTOP
                | WINDOW_STYLE(LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS | LVS_NOSORTHEADER),
            WINDOW_EX_STYLE(0),
            LIST,
            [24, 49, 592, 230],
        );
        let theme = if dark {
            w!("DarkMode_Explorer")
        } else {
            w!("Explorer")
        };
        let _ = SetWindowTheme(list, theme, PCWSTR::null());
        SendMessageW(
            list,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            WPARAM(0),
            LPARAM((LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize),
        );
        SendMessageW(
            list,
            LVM_SETBKCOLOR,
            WPARAM(0),
            LPARAM(shade.list.0 as isize),
        );
        SendMessageW(
            list,
            LVM_SETTEXTBKCOLOR,
            WPARAM(0),
            LPARAM(CLR_NONE as isize),
        );
        SendMessageW(
            list,
            LVM_SETTEXTCOLOR,
            WPARAM(0),
            LPARAM(shade.text.0 as isize),
        );
        let header = HWND(SendMessageW(list, LVM_GETHEADER, WPARAM(0), LPARAM(0)).0 as *mut c_void);
        let _ = SetWindowTheme(header, theme, PCWSTR::null());
        for (index, label, width) in [(0, "Ação", 275), (1, "Atalho", 307)] {
            let mut name = wz(&tr(label));
            let column = LVCOLUMNW {
                mask: LVCF_TEXT | LVCF_WIDTH,
                cx: px(width),
                pszText: comum::windows::core::PWSTR(name.as_mut_ptr()),
                ..Default::default()
            };
            SendMessageW(
                list,
                LVM_INSERTCOLUMNW,
                WPARAM(index),
                LPARAM((&column as *const LVCOLUMNW) as isize),
            );
        }
        let status = child(
            w!("STATIC"),
            HELP,
            WINDOW_STYLE(0),
            WINDOW_EX_STYLE(0),
            STATUS,
            [24, 293, 592, 42],
        );
        let button = |label, id, rect| {
            child(
                w!("BUTTON"),
                label,
                WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                WINDOW_EX_STYLE(0),
                id,
                rect,
            )
        };
        let edit = button(CHANGE, EDIT, [24, 350, 118, 32]);
        button("&Limpar", CLEAR, [150, 350, 110, 32]);
        button("&Restaurar padrões", RESET, [268, 350, 194, 32]);
        button("&Fechar", CLOSE, [510, 350, 106, 32]);
        let ui = Controls {
            window,
            list,
            status,
            edit,
            font,
            background,
            colors: shade,
        };
        UI.set(Some(ui));
        let _ = SetWindowSubclass(header, Some(header_proc), 1, 0);
        refresh(ui, 0);
        let _ = ShowWindow(window, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(window);
        let _ = SetFocus(list);
    }
}

unsafe extern "system" fn header_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if let Some(ui) = UI.get().filter(|_| message == WM_PAINT) {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(window, &mut ps);
        let mut client = RECT::default();
        let _ = GetClientRect(window, &mut client);
        let face = CreateSolidBrush(ui.colors.button);
        FillRect(dc, &client, face);
        let _ = DeleteObject(face);
        let border = CreateSolidBrush(ui.colors.border);
        client.top = client.bottom - 1;
        FillRect(dc, &client, border);
        let font = SelectObject(dc, ui.font);
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, ui.colors.text);
        for (index, label) in ["Ação", "Atalho"].into_iter().enumerate() {
            let mut item = RECT::default();
            if SendMessageW(
                window,
                HDM_GETITEMRECT,
                WPARAM(index),
                LPARAM((&mut item as *mut RECT) as isize),
            )
            .0 != 0
            {
                let edge = RECT {
                    left: item.right - 1,
                    ..item
                };
                FillRect(dc, &edge, border);
                item.left += 6;
                let mut title = wz(&tr(label));
                DrawTextW(dc, &mut title, &mut item, DT_SINGLELINE | DT_VCENTER);
            }
        }
        SelectObject(dc, font);
        let _ = DeleteObject(border);
        let _ = EndPaint(window, &ps);
        return LRESULT(0);
    }
    DefSubclassProc(window, message, wparam, lparam)
}

pub fn handle_message(msg: &MSG) -> bool {
    let Some(ui) = UI.get() else { return false };
    unsafe {
        if msg.hwnd != ui.window && !IsChild(ui.window, msg.hwnd).as_bool() {
            return false;
        }
        if msg.message == WM_KEYDOWN && msg.wParam.0 == VK_ESCAPE.0 as usize {
            let _ = DestroyWindow(ui.window);
            return true;
        }
        IsDialogMessageW(ui.window, msg).as_bool()
    }
}

unsafe fn refresh(ui: Controls, selected: usize) {
    SendMessageW(ui.list, LVM_DELETEALLITEMS, WPARAM(0), LPARAM(0));
    for (index, binding) in hotkeys::bindings().into_iter().enumerate() {
        let shortcut = match binding.chord {
            Some(chord) if binding.active => chord.label(),
            Some(chord) => format!("{} · {}", chord.label(), tr("Indisponível (conflito)")),
            None => tr("Sem atalho"),
        };
        let mut action = wz(&binding.action.label());
        let mut chord = wz(&shortcut);
        let mut item = LVITEMW {
            mask: LVIF_TEXT,
            iItem: index as i32,
            pszText: comum::windows::core::PWSTR(action.as_mut_ptr()),
            ..Default::default()
        };
        SendMessageW(
            ui.list,
            LVM_INSERTITEMW,
            WPARAM(0),
            LPARAM((&item as *const LVITEMW) as isize),
        );
        item.iSubItem = 1;
        item.pszText = comum::windows::core::PWSTR(chord.as_mut_ptr());
        SendMessageW(
            ui.list,
            LVM_SETITEMTEXTW,
            WPARAM(index),
            LPARAM((&item as *const LVITEMW) as isize),
        );
    }
    let state = LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED.0 | LVIS_FOCUSED.0);
    let item = LVITEMW {
        state,
        stateMask: state,
        ..Default::default()
    };
    SendMessageW(
        ui.list,
        LVM_SETITEMSTATE,
        WPARAM(selected),
        LPARAM((&item as *const LVITEMW) as isize),
    );
}

unsafe fn status(ui: Controls, message: &str) {
    let _ = SetWindowTextW(ui.status, pc(&wz(message)));
    NotifyWinEvent(EVENT_OBJECT_NAMECHANGE, ui.status, OBJID_CLIENT.0, 0);
}

unsafe fn draw_button(ui: Controls, item: &DRAWITEMSTRUCT) {
    let dc = item.hDC;
    let mut bounds = item.rcItem;
    FillRect(dc, &bounds, ui.background);
    let has = |flag: ODS_FLAGS| item.itemState.0 & flag.0 != 0;
    let engaged = has(ODS_SELECTED);
    let face = CreateSolidBrush(if engaged {
        ui.colors.border
    } else {
        ui.colors.button
    });
    let edge = CreatePen(PS_SOLID, 1, ui.colors.border);
    let (old_brush, old_pen) = (SelectObject(dc, face), SelectObject(dc, edge));
    let radius = (bounds.bottom - bounds.top) / 3;
    let _ = RoundRect(
        dc,
        bounds.left,
        bounds.top,
        bounds.right,
        bounds.bottom,
        radius,
        radius,
    );
    SelectObject(dc, old_brush);
    SelectObject(dc, old_pen);
    let _ = DeleteObject(face);
    let _ = DeleteObject(edge);
    let old_font = SelectObject(dc, ui.font);
    SetTextColor(dc, ui.colors.text);
    SetBkMode(dc, TRANSPARENT);
    let mut label = [0u16; 128];
    let len = GetWindowTextW(item.hwndItem, &mut label) as usize;
    let mut format = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
    if has(ODS_NOACCEL) {
        format |= DT_HIDEPREFIX;
    }
    DrawTextW(dc, &mut label[..len], &mut bounds, format);
    SelectObject(dc, old_font);
    if has(ODS_FOCUS) && !has(ODS_NOFOCUSRECT) {
        let _ = InflateRect(&mut bounds, -4, -4);
        let _ = DrawFocusRect(dc, &bounds);
    }
}

unsafe fn start_capture(ui: Controls, action: Action) {
    let instance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
    let Ok(hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), instance, 0) else {
        status(ui, &tr("Não foi possível iniciar a gravação do atalho."));
        return;
    };
    CAPTURE.set(Some(Capture {
        action,
        hook,
        pressed: None,
    }));
    hotkeys::pause();
    let _ = SetWindowTextW(ui.edit, pc(&wz(&tr(CANCEL))));
    status(ui, &tr("Pressione o novo atalho. Esc cancela."));
}

unsafe fn stop_capture(ui: Controls) {
    if let Some(capture) = CAPTURE.take() {
        let _ = UnhookWindowsHookEx(capture.hook);
        hotkeys::resume();
        let _ = SetWindowTextW(ui.edit, pc(&wz(&tr(CHANGE))));
        status(ui, &tr(HELP));
    }
}

unsafe extern "system" fn key_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if let (Some(ui), Some(mut capture)) = (UI.get(), CAPTURE.get()) {
        if code == HC_ACTION as i32 && GetForegroundWindow() == ui.window {
            let key = VIRTUAL_KEY((*(lparam.0 as *const KBDLLHOOKSTRUCT)).vkCode as u16);
            match key {
                VK_CONTROL | VK_LCONTROL | VK_RCONTROL | VK_MENU | VK_LMENU | VK_RMENU
                | VK_SHIFT | VK_LSHIFT | VK_RSHIFT | VK_LWIN | VK_RWIN => {}
                _ => {
                    if wparam.0 == WM_KEYDOWN as usize || wparam.0 == WM_SYSKEYDOWN as usize {
                        if capture.pressed.is_none() {
                            let mut modifiers = HOT_KEY_MODIFIERS(0);
                            for (vk, flag) in [
                                (VK_CONTROL, MOD_CONTROL),
                                (VK_MENU, MOD_ALT),
                                (VK_SHIFT, MOD_SHIFT),
                                (VK_LWIN, MOD_WIN),
                                (VK_RWIN, MOD_WIN),
                            ] {
                                if GetAsyncKeyState(vk.0.into()) < 0 {
                                    modifiers |= flag;
                                }
                            }
                            capture.pressed = Some((key, modifiers));
                            CAPTURE.set(Some(capture));
                        }
                    } else if let Some((pressed, modifiers)) = capture.pressed {
                        if key == pressed {
                            capture.pressed = None;
                            CAPTURE.set(Some(capture));
                            let _ = PostMessageW(
                                ui.window,
                                KEY_CAPTURED,
                                WPARAM(key.0 as usize),
                                LPARAM(modifiers.0 as isize),
                            );
                        }
                    }
                    return LRESULT(1);
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some(ui) = UI.get().filter(|ui| ui.window == window) else {
        return DefWindowProcW(window, message, wparam, lparam);
    };
    let selected = || {
        SendMessageW(
            ui.list,
            LVM_GETNEXTITEM,
            WPARAM(usize::MAX),
            LPARAM(LVNI_SELECTED as isize),
        )
        .0 as usize
    };
    match message {
        WM_COMMAND => {
            let index = selected();
            let action = hotkeys::ALL.get(index).copied();
            match (wparam.0 & 0xffff, wparam.0 >> 16) {
                (EDIT, 0) => {
                    if CAPTURE.get().is_some() {
                        stop_capture(ui);
                    } else if let Some(action) = action {
                        start_capture(ui, action);
                    }
                }
                (CLEAR, 0) => {
                    stop_capture(ui);
                    if let Some(action) = action {
                        let result = hotkeys::set(action, None);
                        refresh(ui, index);
                        status(
                            ui,
                            &result.map_or_else(|error| error.label(), |()| tr("Atalho removido.")),
                        );
                    }
                }
                (RESET, 0) => {
                    stop_capture(ui);
                    let prompt = wz(&tr(
                        "Restaurar todos os atalhos de captura aos valores padrão?",
                    ));
                    if MessageBoxW(
                        window,
                        pc(&prompt),
                        pc(&wz(&tr(TITLE))),
                        MB_YESNO | MB_ICONQUESTION,
                    ) == IDYES
                    {
                        let result = hotkeys::reset();
                        refresh(ui, index);
                        status(
                            ui,
                            &result.map_or_else(
                                |error| error.label(),
                                |()| tr("Atalhos padrão restaurados."),
                            ),
                        );
                    }
                }
                (CLOSE, 0) => {
                    let _ = DestroyWindow(window);
                }
                _ => {}
            }
        }
        WM_NOTIFY => {
            let notification = &*(lparam.0 as *const NMHDR);
            if notification.hwndFrom == ui.list && notification.code == NM_DBLCLK {
                let _ = PostMessageW(window, WM_COMMAND, WPARAM(EDIT), LPARAM(0));
            }
        }
        WM_DRAWITEM => {
            let item = &*(lparam.0 as *const DRAWITEMSTRUCT);
            if item.CtlType == ODT_BUTTON {
                draw_button(ui, item);
                return LRESULT(1);
            }
        }
        WM_ERASEBKGND => {
            let mut bounds = RECT::default();
            let _ = GetClientRect(window, &mut bounds);
            FillRect(HDC(wparam.0 as *mut _), &bounds, ui.background);
            return LRESULT(1);
        }
        WM_CTLCOLORSTATIC => {
            let dc = HDC(wparam.0 as *mut _);
            SetTextColor(dc, ui.colors.text);
            SetBkColor(dc, ui.colors.background);
            return LRESULT(ui.background.0 as isize);
        }
        KEY_CAPTURED => {
            if let Some(capture) = CAPTURE.get() {
                let key = VIRTUAL_KEY(wparam.0 as u16);
                let modifiers = HOT_KEY_MODIFIERS(lparam.0 as u32);
                if key == VK_ESCAPE && modifiers.0 == 0 {
                    stop_capture(ui);
                } else if let Some(chord) = Chord::new(modifiers, key) {
                    stop_capture(ui);
                    let index = hotkeys::ALL
                        .iter()
                        .position(|action| *action == capture.action)
                        .unwrap_or(0);
                    let swapped = hotkeys::bindings().into_iter().find(|binding| {
                        binding.action != capture.action && binding.chord == Some(chord)
                    });
                    let result = hotkeys::set(capture.action, Some(chord));
                    refresh(ui, index);
                    let notice = result.map_or_else(
                        |error| error.label(),
                        |()| {
                            swapped.map_or_else(
                                || tr("Atalho atualizado."),
                                |binding| {
                                    tr("Atalhos trocados com {ação}.")
                                        .replace("{ação}", &binding.action.label())
                                },
                            )
                        },
                    );
                    status(ui, &notice);
                    let _ = SetFocus(ui.list);
                } else {
                    status(
                        ui,
                        &tr("Combinação inválida. Tente outro atalho ou pressione Esc."),
                    );
                }
            }
        }
        WM_ACTIVATE if wparam.0 & 0xffff == WA_INACTIVE as usize => stop_capture(ui),
        WM_DESTROY => {
            stop_capture(ui);
            UI.set(None);
            let _ = DeleteObject(ui.font);
            let _ = DeleteObject(ui.background);
        }
        _ => return DefWindowProcW(window, message, wparam, lparam),
    }
    LRESULT(0)
}
