//! Janela de configuração dos atalhos globais da Captura.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use comum::capture_paint::{self, CENTER, LEFT, RIGHT};
use comum::idioma::tr;
use comum::rf;
use comum::windows::core::{w, PCWSTR};
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_NORMAL as NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD as SEMIBOLD,
};
use comum::windows::Win32::Graphics::Dwm::*;
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use comum::windows::Win32::System::SystemServices::SS_OWNERDRAW;
use comum::windows::Win32::UI::Accessibility::NotifyWinEvent;
use comum::windows::Win32::UI::Controls::*;
use comum::windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, SystemParametersInfoForDpi};
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::{pc, wz};

use crate::capture_chrome;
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
const MORE: usize = 105;
const STATUS: usize = 106;
const HEADER: i32 = 107;
const CONTENT: i32 = 109;
const NAV: usize = 110;
const WIDTH: i32 = 720;
const HEIGHT: i32 = 523;
const KEY_CAPTURED: u32 = WM_APP + 1;

#[derive(Clone, Copy)]
struct Controls {
    window: HWND,
    list: HWND,
    status: HWND,
    edit: HWND,
    font: HFONT,
    title_font: HFONT,
    row_size: HIMAGELIST,
    scale: f32,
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
    selected: COLORREF,
    group: COLORREF,
    row: COLORREF,
    sidebar: COLORREF,
}

fn colors(dark: bool) -> Colors {
    let rgb = comum::app2d::colorref;
    if dark {
        Colors {
            background: rgb(30, 30, 33),
            list: rgb(30, 30, 33),
            text: rgb(242, 242, 247),
            button: rgb(55, 55, 59),
            border: rgb(78, 80, 90),
            selected: rgb(38, 68, 109),
            group: rgb(178, 179, 194),
            row: rgb(41, 42, 48),
            sidebar: rgb(36, 36, 42),
        }
    } else {
        Colors {
            background: rgb(247, 247, 249),
            list: rgb(247, 247, 249),
            text: rgb(29, 29, 31),
            button: rgb(255, 255, 255),
            border: rgb(211, 214, 224),
            selected: rgb(215, 232, 255),
            group: rgb(83, 87, 100),
            row: rgb(234, 237, 245),
            sidebar: rgb(237, 239, 246),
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
    static NAV_SELECTION: Cell<usize> = const { Cell::new(0) };
    static UI: Cell<Option<Controls>> = const { Cell::new(None) };
    static CAPTURE: Cell<Option<Capture>> = const { Cell::new(None) };
    static INLINE_ERROR: RefCell<Option<(usize, String)>> = const { RefCell::new(None) };
}

unsafe fn message_font(scale: f32, title: bool) -> HFONT {
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    let _ = SystemParametersInfoForDpi(
        SPI_GETNONCLIENTMETRICS.0,
        metrics.cbSize,
        Some((&mut metrics as *mut NONCLIENTMETRICSW).cast()),
        0,
        (scale * 96.0).round() as u32,
    );
    metrics.lfMessageFont.lfHeight = -((if title { 18.0 } else { 14.0 }) * scale).round() as i32;
    if title {
        metrics.lfMessageFont.lfWeight = 600;
    }
    CreateFontIndirectW(&metrics.lfMessageFont)
}

unsafe fn relayout(ui: Controls, suggested: RECT, dpi: u32) {
    let monitor = MonitorFromRect(&suggested, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
        return;
    }
    let work = info.rcWork;
    let scale = (dpi as f32 / 96.0)
        .min((work.right - work.left) as f32 / (WIDTH + 24) as f32)
        .min((work.bottom - work.top) as f32 / (HEIGHT + 45) as f32);
    let px = |value: f32| (value * scale).round() as i32;
    let mut outer = RECT {
        right: px(WIDTH as f32),
        bottom: px(HEIGHT as f32),
        ..Default::default()
    };
    let _ = AdjustWindowRectExForDpi(
        &mut outer,
        WS_OVERLAPPEDWINDOW,
        false,
        WS_EX_CONTROLPARENT,
        dpi,
    );
    let width = outer.right - outer.left;
    let height = outer.bottom - outer.top;
    let font = message_font(scale, false);
    let title_font = message_font(scale, true);
    let rows = ImageList_Create(1, px(31.0).max(1), ILC_COLOR32, 1, 0);
    UI.set(Some(Controls {
        font,
        title_font,
        row_size: rows,
        scale,
        ..ui
    }));
    let _ = SetWindowPos(
        ui.window,
        None,
        suggested.left,
        suggested.top,
        width,
        height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    for id in [
        HEADER,
        CONTENT,
        NAV as i32,
        NAV as i32 + 1,
        NAV as i32 + 2,
        NAV as i32 + 3,
        LIST as i32,
        STATUS as i32,
        EDIT as i32,
        MORE as i32,
    ] {
        if let Ok(child) = GetDlgItem(ui.window, id) {
            let child_font = if matches!(id, HEADER | CONTENT) {
                title_font
            } else {
                font
            };
            SendMessageW(child, WM_SETFONT, WPARAM(child_font.0 as usize), LPARAM(1));
        }
    }
    SendMessageW(
        ui.list,
        LVM_SETIMAGELIST,
        WPARAM(LVSIL_SMALL as usize),
        LPARAM(rows.0 as isize),
    );
    layout(UI.get().unwrap());
    let _ = ImageList_Destroy(ui.row_size);
    let _ = DeleteObject(ui.font);
    let _ = DeleteObject(ui.title_font);
}

pub fn show() {
    show_with(comum::app2d::dark());
}

fn show_with(dark: bool) {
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
        let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
        let ex = WS_EX_CONTROLPARENT;
        let work = monitor.work;
        // Preserve os controles em telas cujo espaço útil é menor que o tamanho preferido.
        let scale = monitor
            .sc
            .min((work.right - work.left) as f32 / (WIDTH + 24) as f32)
            .min((work.bottom - work.top) as f32 / (HEIGHT + 45) as f32);
        let px = |dip: i32| (dip as f32 * scale).round() as i32;
        let mut outer = RECT {
            left: 0,
            top: 0,
            right: px(WIDTH),
            bottom: px(HEIGHT),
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

        let font = message_font(scale, false);
        let title_font = message_font(scale, true);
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
        let title = child(
            w!("STATIC"),
            "Ajustes",
            WINDOW_STYLE(SS_OWNERDRAW.0),
            WINDOW_EX_STYLE(0),
            HEADER as usize,
            [89, 11, 505, 26],
        );
        let window_heading = crate::localized("Ajustes", "Settings", "Réglages");
        let _ = SetWindowTextW(title, pc(&wz(&window_heading)));
        SendMessageW(title, WM_SETFONT, WPARAM(title_font.0 as usize), LPARAM(0));
        let content = child(
            w!("STATIC"),
            "Atalhos",
            WINDOW_STYLE(SS_OWNERDRAW.0),
            WINDOW_EX_STYLE(0),
            CONTENT as usize,
            [178, 61, 442, 25],
        );
        SendMessageW(
            content,
            WM_SETFONT,
            WPARAM(title_font.0 as usize),
            LPARAM(0),
        );
        let list = child(
            WC_LISTVIEWW,
            "",
            WS_TABSTOP
                | WINDOW_STYLE(LVS_SHAREIMAGELISTS)
                | WINDOW_STYLE(LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS | LVS_NOCOLUMNHEADER),
            WINDOW_EX_STYLE(0),
            LIST,
            [24, 57, 592, 390],
        );
        let row_size = ImageList_Create(1, px(31).max(1), ILC_COLOR32, 1, 0);
        SendMessageW(
            list,
            LVM_SETIMAGELIST,
            WPARAM(LVSIL_SMALL as usize),
            LPARAM(row_size.0 as isize),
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
        let column = LVCOLUMNW {
            mask: LVCF_WIDTH,
            cx: px(560),
            ..Default::default()
        };
        SendMessageW(
            list,
            LVM_INSERTCOLUMNW,
            WPARAM(0),
            LPARAM((&column as *const LVCOLUMNW) as isize),
        );
        let status = child(
            w!("STATIC"),
            HELP,
            WINDOW_STYLE(SS_OWNERDRAW.0),
            WINDOW_EX_STYLE(0),
            STATUS,
            [24, 414, 592, 42],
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
        for (index, label) in ["Atalhos", "Imagem", "Vídeo", "Outros"]
            .into_iter()
            .enumerate()
        {
            button(label, NAV + index, [14, 58 + index as i32 * 35, 136, 31]);
        }
        let edit = button(CHANGE, EDIT, [24, 470, 118, 32]);
        button("Mais opções", MORE, [616, 470, 86, 32]);
        let ui = Controls {
            window,
            list,
            status,
            edit,
            font,
            title_font,
            row_size,
            scale,
            background,
            colors: shade,
        };
        NAV_SELECTION.set(0);
        UI.set(Some(ui));
        capture_chrome::create(window, instance, scale);
        let _ = SetWindowPos(
            window,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
        );
        layout(ui);
        refresh(ui, 0);
        let _ = ShowWindow(window, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(window);
        let _ = SetFocus(list);
    }
}

unsafe fn layout(ui: Controls) {
    let px = |value: i32| (value as f32 * ui.scale).round() as i32;
    let mut client = RECT::default();
    let _ = GetClientRect(ui.window, &mut client);
    let delta_x = (client.right - px(WIDTH)).max(0);
    let delta_y = client.bottom - px(HEIGHT);
    capture_chrome::place(ui.window, ui.scale);
    for (id, x, y, width, height, dx, dy, dw, dh) in [
        (HEADER as usize, 89, 11, 505, 26, 0, 0, 0, 0),
        (CONTENT as usize, 177, 60, 502, 25, 0, 0, delta_x, 0),
        (NAV, 12, 57, 136, 31, 0, 0, 0, 0),
        (NAV + 1, 12, 105, 136, 31, 0, 0, 0, 0),
        (NAV + 2, 12, 140, 136, 31, 0, 0, 0, 0),
        (NAV + 3, 12, 175, 136, 31, 0, 0, 0, 0),
        (LIST, 176, 89, 526, 351, 0, 0, delta_x, delta_y),
        (STATUS, 176, 448, 526, 33, 0, delta_y, delta_x, 0),
        (EDIT, 544, 482, 112, 31, delta_x, delta_y, 0, 0),
        (MORE, 664, 482, 38, 31, delta_x, delta_y, 0, 0),
    ] {
        if let Ok(child) = GetDlgItem(ui.window, id as i32) {
            let _ = SetWindowPos(
                child,
                None,
                px(x) + dx,
                px(y) + dy,
                px(width) + dw,
                (px(height) + dh).max(px(30)),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
    let mut list_area = RECT::default();
    let _ = GetClientRect(ui.list, &mut list_area);
    SendMessageW(
        ui.list,
        LVM_SETCOLUMNWIDTH,
        WPARAM(0),
        LPARAM((list_area.right - px(24)).max(1) as isize),
    );
}

fn group(row: usize) -> Option<String> {
    match row {
        0 => Some(crate::localized("Imagem", "Image", "Image")),
        4 => Some(crate::localized("Vídeo", "Video", "Vidéo")),
        8 => Some(crate::localized(
            "Outros atalhos",
            "Other shortcuts",
            "Autres raccourcis",
        )),
        _ => None,
    }
}

fn action_row(index: usize) -> usize {
    index
        + if index < 3 {
            1
        } else if index < 6 {
            2
        } else {
            3
        }
}

fn row_action(row: usize) -> Option<usize> {
    match row {
        1..=3 => Some(row - 1),
        5..=7 => Some(row - 2),
        9..=15 => Some(row - 3),
        _ => None,
    }
}

fn action_label(index: usize, action: Action) -> String {
    if index < 6 {
        return match index % 3 {
            0 => crate::localized("Tela", "Screen", "Écran"),
            1 => crate::localized("Janela", "Window", "Fenêtre"),
            _ => crate::localized("Região", "Area", "Zone"),
        };
    }
    action.label()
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
        if msg.hwnd == ui.list && msg.message == WM_KEYDOWN {
            let direction = match VIRTUAL_KEY(msg.wParam.0 as u16) {
                VK_UP => -1,
                VK_DOWN => 1,
                _ => 0,
            };
            if direction != 0 {
                let row = SendMessageW(
                    ui.list,
                    LVM_GETNEXTITEM,
                    WPARAM(usize::MAX),
                    LPARAM(LVNI_SELECTED as isize),
                )
                .0;
                let next = if direction > 0 {
                    ((row + 1).max(0) as usize..16).find_map(row_action)
                } else {
                    (0..row.max(0) as usize).rev().find_map(row_action)
                };
                if let Some(next) = next {
                    select_action(ui, next);
                }
                return true;
            }
        }

        IsDialogMessageW(ui.window, msg).as_bool()
    }
}

unsafe fn refresh(ui: Controls, selected: usize) {
    SendMessageW(ui.list, LVM_DELETEALLITEMS, WPARAM(0), LPARAM(0));
    let bindings = hotkeys::bindings();
    for row in 0..16 {
        let name = group(row).or_else(|| {
            let index = row_action(row)?;
            let binding = bindings.get(index)?;
            let shortcut = INLINE_ERROR
                .with_borrow(|error| {
                    error
                        .as_ref()
                        .filter(|(row, _)| *row == index)
                        .map(|(_, text)| text.clone())
                })
                .unwrap_or_else(|| match binding.chord {
                    Some(chord) if binding.active => chord.label(),
                    Some(chord) => format!("{} · {}", chord.label(), tr("Indisponível (conflito)")),
                    None => tr("Sem atalho"),
                });
            Some(format!("{}, {shortcut}", binding.action.label()))
        });
        let Some(name) = name else { continue };
        let mut name = wz(&name);
        let item = LVITEMW {
            mask: LVIF_TEXT,
            iItem: row as i32,
            pszText: comum::windows::core::PWSTR(name.as_mut_ptr()),
            ..Default::default()
        };
        SendMessageW(
            ui.list,
            LVM_INSERTITEMW,
            WPARAM(0),
            LPARAM((&item as *const LVITEMW) as isize),
        );
    }
    select_action(ui, selected);
    layout(ui);
}

unsafe fn select_action(ui: Controls, selected: usize) {
    if selected >= hotkeys::ALL.len() {
        return;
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
        WPARAM(action_row(selected)),
        LPARAM((&item as *const LVITEMW) as isize),
    );
    SendMessageW(
        ui.list,
        LVM_ENSUREVISIBLE,
        WPARAM(action_row(selected)),
        LPARAM(0),
    );
}

unsafe fn status(ui: Controls, message: &str) {
    let _ = SetWindowTextW(ui.status, pc(&wz(message)));
    NotifyWinEvent(EVENT_OBJECT_NAMECHANGE, ui.status, OBJID_CLIENT.0, 0);
}

unsafe fn draw_button(ui: Controls, item: &DRAWITEMSTRUCT) {
    let id = item.CtlID as usize;
    let navigation = (NAV..NAV + 4).contains(&id);
    let background = if navigation {
        ui.colors.sidebar
    } else {
        ui.colors.background
    };
    let accent = comum::app2d::colorref(28, 102, 221);
    let has = |flag: ODS_FLAGS| item.itemState.0 & flag.0 != 0;
    let engaged = has(ODS_SELECTED);
    let selected = navigation && NAV_SELECTION.get() == id - NAV;
    let ink = if selected {
        comum::app2d::colorref(255, 255, 255)
    } else {
        ui.colors.text
    };
    let mut label = [0u16; 128];
    let len = GetWindowTextW(item.hwndItem, &mut label) as usize;
    let label = if id == MORE {
        "⋯".to_owned()
    } else {
        String::from_utf16_lossy(&label[..len]).replace('&', "")
    };
    capture_paint::draw(item.hDC, item.rcItem, ui.scale, |paint| {
        let bounds = rf(0.0, 0.0, paint.width, paint.height);
        paint.clear(background);
        if selected || engaged || !navigation {
            let fill = if selected {
                accent
            } else if engaged {
                ui.colors.selected
            } else {
                ui.colors.row
            };
            paint.box_fill(bounds, 8.0, fill);
        }
        let left = if navigation {
            let icons = ["\u{e765}", "\u{eb9f}", "\u{e714}", "⋯"];
            if id == NAV + 3 {
                paint.label(
                    icons[id - NAV],
                    rf(5.0, 0.0, 28.0, paint.height),
                    18.0,
                    NORMAL,
                    ink,
                    CENTER,
                );
            } else {
                paint.icon(icons[id - NAV], rf(5.0, 0.0, 28.0, paint.height), 16.0, ink);
            }
            35.0
        } else {
            6.0
        };
        let align = if navigation { LEFT } else { CENTER };
        paint.label(
            &label,
            rf(left, 0.0, paint.width - 6.0, paint.height),
            14.0,
            NORMAL,
            ink,
            align,
        );
        if has(ODS_FOCUS) && !has(ODS_NOFOCUSRECT) {
            paint.frame(
                rf(1.0, 1.0, paint.width - 1.0, paint.height - 1.0),
                8.0,
                ui.colors.group,
                1.25,
            );
        }
    });
}

unsafe fn draw_shortcut(ui: Controls, draw: &mut NMLVCUSTOMDRAW) -> LRESULT {
    let stage = draw.nmcd.dwDrawStage.0;
    if stage == CDDS_PREPAINT.0 {
        return LRESULT(CDRF_NOTIFYITEMDRAW as isize);
    }
    if stage != CDDS_ITEMPREPAINT.0 {
        return LRESULT(CDRF_DODEFAULT as isize);
    }
    let row = draw.nmcd.dwItemSpec;
    let mut bounds = RECT::default();
    if SendMessageW(
        ui.list,
        LVM_GETITEMRECT,
        WPARAM(row),
        LPARAM((&mut bounds as *mut RECT) as isize),
    )
    .0 == 0
    {
        return LRESULT(CDRF_DODEFAULT as isize);
    }
    let mut client = RECT::default();
    let _ = GetClientRect(ui.list, &mut client);
    bounds.right = client.right;
    capture_paint::draw(draw.nmcd.hdc, bounds, ui.scale, |paint| {
        paint.clear(ui.colors.list);
        let (width, height) = (paint.width, paint.height);
        if let Some(label) = group(row) {
            paint.label(
                &label,
                rf(1.0, 1.0, width - 2.0, height),
                13.0,
                SEMIBOLD,
                ui.colors.group,
                LEFT,
            );
            return;
        }
        let Some(index) = row_action(row) else { return };
        let Some(binding) = hotkeys::bindings().into_iter().nth(index) else {
            return;
        };
        let edit = CAPTURE
            .get()
            .is_some_and(|capture| capture.action == binding.action);
        let error = INLINE_ERROR.with_borrow(|error| {
            error
                .as_ref()
                .filter(|(row, _)| *row == index)
                .map(|(_, text)| text.clone())
        });
        let selected = SendMessageW(
            ui.list,
            LVM_GETITEMSTATE,
            WPARAM(row),
            LPARAM(LVIS_SELECTED.0 as isize),
        )
        .0 != 0;
        paint.box_fill(
            rf(0.0, 1.0, width, height - 1.0),
            8.0,
            if selected {
                ui.colors.selected
            } else {
                ui.colors.row
            },
        );
        let left = if index < 6 {
            paint.target_icon(index % 3, 18.0, height / 2.0, ui.colors.group, 0.72);
            36.0
        } else {
            12.0
        };
        let right = width - 11.0;
        let mut last_key = right;
        let keycaps = binding
            .chord
            .filter(|_| !edit && error.is_none())
            .map(Chord::keycaps);
        if let Some(keys) = keycaps {
            for key in keys.iter().rev() {
                let key_width = (paint.label_width(key, 13.0) + 13.0).max(25.0);
                let cap = rf(
                    last_key - key_width,
                    (height - 21.0) / 2.0,
                    last_key,
                    (height + 21.0) / 2.0,
                );
                paint.box_fill(cap, 6.0, ui.colors.button);
                paint.frame(cap, 6.0, ui.colors.border, 0.7);
                paint.label(key, cap, 13.0, NORMAL, ui.colors.text, CENTER);
                last_key = cap.left - 4.0;
            }
        }
        let conflict = if ui.colors.list == colors(true).list {
            comum::app2d::colorref(255, 164, 151)
        } else {
            comum::app2d::colorref(158, 36, 27)
        };
        let (status, ink) = if let Some(error) = error {
            (error, conflict)
        } else if edit {
            (tr("Pressione o novo atalho. Esc cancela."), ui.colors.text)
        } else if binding.chord.is_none() {
            (tr("Sem atalho"), ui.colors.group)
        } else if !binding.active {
            (tr("Indisponível (conflito)"), conflict)
        } else {
            (String::new(), ui.colors.group)
        };
        let label_end = if status.is_empty() {
            last_key - 10.0
        } else {
            (width * 0.48).max(left + 30.0)
        };
        paint.label(
            &action_label(index, binding.action),
            rf(left, 0.0, label_end, height),
            14.0,
            NORMAL,
            ui.colors.text,
            LEFT,
        );
        if !status.is_empty() {
            paint.label(
                &status,
                rf(label_end + 6.0, 0.0, last_key, height),
                12.0,
                NORMAL,
                ink,
                RIGHT,
            );
        }
    });
    LRESULT(CDRF_SKIPDEFAULT as isize)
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
    INLINE_ERROR.with_borrow_mut(|error| *error = None);
    refresh(ui, action as usize);
    let _ = SetWindowTextW(ui.edit, pc(&wz(&tr(CANCEL))));
    status(ui, &tr("Pressione o novo atalho. Esc cancela."));
}

unsafe fn stop_capture(ui: Controls) {
    if let Some(capture) = CAPTURE.take() {
        let _ = UnhookWindowsHookEx(capture.hook);
        hotkeys::resume();
        let _ = InvalidateRect(ui.list, None, false);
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
    if message == WM_NCCALCSIZE {
        return capture_chrome::nccalc(window, wparam, lparam);
    }
    let Some(ui) = UI.get().filter(|ui| ui.window == window) else {
        return DefWindowProcW(window, message, wparam, lparam);
    };
    let selected = || {
        row_action(
            SendMessageW(
                ui.list,
                LVM_GETNEXTITEM,
                WPARAM(usize::MAX),
                LPARAM(LVNI_SELECTED as isize),
            )
            .0 as usize,
        )
        .unwrap_or(usize::MAX)
    };
    match message {
        WM_COMMAND => {
            if capture_chrome::command(window, wparam) {
                return LRESULT(0);
            }
            let index = selected();
            let action = hotkeys::ALL.get(index).copied();
            match (wparam.0 & 0xffff, wparam.0 >> 16) {
                (NAV..=113, 0) => {
                    stop_capture(ui);
                    let nav = (wparam.0 & 0xFFFF) - NAV;
                    NAV_SELECTION.set(nav);
                    let row = [0, 0, 4, 8][nav];
                    let index = [0, 0, 3, 6][nav];
                    select_action(ui, index);
                    let mut top = RECT::default();
                    SendMessageW(
                        ui.list,
                        LVM_GETITEMRECT,
                        WPARAM(row),
                        LPARAM((&mut top as *mut RECT) as isize),
                    );
                    SendMessageW(ui.list, LVM_SCROLL, WPARAM(0), LPARAM(top.top as isize));
                    for id in NAV..NAV + 4 {
                        if let Ok(button) = GetDlgItem(window, id as i32) {
                            let _ = InvalidateRect(button, None, false);
                        }
                    }
                }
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
                        INLINE_ERROR.with_borrow_mut(|error| *error = None);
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
                        INLINE_ERROR.with_borrow_mut(|error| *error = None);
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
                (MORE, 0) => {
                    if let Ok(button) = GetDlgItem(window, MORE as i32) {
                        let mut rect = RECT::default();
                        let _ = GetWindowRect(button, &mut rect);
                        let point = POINT {
                            x: rect.right - (104.0 * ui.scale) as i32,
                            y: rect.bottom,
                        };
                        let items = [
                            comum::ctxmenu::Item::new(tr("Limpar"), CLEAR as i32)
                                .disabled(action.is_none()),
                            comum::ctxmenu::Item::new(tr("Restaurar padrões"), RESET as i32),
                        ];
                        let selected = comum::ctxmenu::show_items(window, point, &items);
                        if selected != 0 {
                            let _ = PostMessageW(
                                window,
                                WM_COMMAND,
                                WPARAM(selected as usize),
                                LPARAM(0),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        WM_NOTIFY => {
            let notification = &*(lparam.0 as *const NMHDR);
            if notification.hwndFrom == ui.list {
                match notification.code {
                    NM_CUSTOMDRAW => {
                        return draw_shortcut(ui, &mut *(lparam.0 as *mut NMLVCUSTOMDRAW))
                    }
                    NM_DBLCLK | NM_CLICK => {
                        let item = &*(lparam.0 as *const NMITEMACTIVATE);
                        let mut rect = RECT::default();
                        let _ = GetClientRect(ui.list, &mut rect);
                        let edit_clicked =
                            notification.code == NM_DBLCLK || item.ptAction.x > rect.right / 2;
                        if row_action(item.iItem as usize).is_some()
                            && edit_clicked
                            && CAPTURE.get().is_none()
                        {
                            let _ = PostMessageW(window, WM_COMMAND, WPARAM(EDIT), LPARAM(0));
                        }
                    }
                    NM_RETURN => {
                        let _ = PostMessageW(window, WM_COMMAND, WPARAM(EDIT), LPARAM(0));
                    }
                    _ => {}
                }
            }
        }
        WM_DRAWITEM => {
            let item = &*(lparam.0 as *const DRAWITEMSTRUCT);
            if capture_chrome::draw(item, ui.colors.background) {
                return LRESULT(1);
            }
            if item.CtlType == ODT_STATIC && matches!(item.CtlID as i32, HEADER | CONTENT | 106) {
                let mut label = [0u16; 280];
                let len = GetWindowTextW(item.hwndItem, &mut label) as usize;
                let label = String::from_utf16_lossy(&label[..len]);
                let heading = item.CtlID as usize != STATUS;
                capture_paint::draw(item.hDC, item.rcItem, ui.scale, |paint| {
                    paint.clear(ui.colors.background);
                    paint.label(
                        &label,
                        rf(0.0, 0.0, paint.width, paint.height),
                        if heading { 18.0 } else { 12.0 },
                        if heading { SEMIBOLD } else { NORMAL },
                        if heading {
                            ui.colors.text
                        } else {
                            ui.colors.group
                        },
                        LEFT,
                    );
                });
                return LRESULT(1);
            }
            if item.CtlType == ODT_BUTTON {
                draw_button(ui, item);
                return LRESULT(1);
            }
        }
        WM_NCHITTEST => return capture_chrome::hit(window, wparam, lparam, ui.scale, f32::MAX),
        WM_SIZE => {
            if wparam.0 != SIZE_MINIMIZED as usize {
                layout(ui);
            }
        }
        WM_GETMINMAXINFO => {
            let metrics = &mut *(lparam.0 as *mut MINMAXINFO);
            metrics.ptMinTrackSize.x = ((WIDTH + 10) as f32 * ui.scale).round() as i32;
            metrics.ptMinTrackSize.y = (495.0 * ui.scale).round() as i32;
        }
        WM_ERASEBKGND => {
            let mut bounds = RECT::default();
            let _ = GetClientRect(window, &mut bounds);
            let dc = HDC(wparam.0 as *mut _);
            FillRect(dc, &bounds, ui.background);
            let px = |value: f32| (value * ui.scale).round() as i32;
            let sidebar = CreateSolidBrush(ui.colors.sidebar);
            FillRect(
                dc,
                &RECT {
                    top: px(capture_chrome::HEIGHT),
                    right: px(159.0),
                    ..bounds
                },
                sidebar,
            );
            let _ = DeleteObject(sidebar);
            let edge = CreateSolidBrush(ui.colors.border);
            FillRect(
                dc,
                &RECT {
                    top: px(capture_chrome::HEIGHT),
                    bottom: px(capture_chrome::HEIGHT) + 1,
                    ..bounds
                },
                edge,
            );
            FillRect(
                dc,
                &RECT {
                    left: px(159.0),
                    right: px(159.0) + 1,
                    top: px(capture_chrome::HEIGHT),
                    ..bounds
                },
                edge,
            );
            let _ = DeleteObject(edge);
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
                    INLINE_ERROR.with_borrow_mut(|error| {
                        *error = result.as_ref().err().map(|error| (index, error.label()));
                    });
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
        WM_DPICHANGED => relayout(ui, *(lparam.0 as *const RECT), (wparam.0 & 0xffff) as u32),
        WM_ACTIVATE if wparam.0 & 0xffff == WA_INACTIVE as usize => stop_capture(ui),
        WM_DESTROY => {
            stop_capture(ui);
            UI.set(None);
            INLINE_ERROR.with_borrow_mut(|error| *error = None);
            SendMessageW(
                ui.list,
                LVM_SETIMAGELIST,
                WPARAM(LVSIL_SMALL as usize),
                LPARAM(0),
            );
            let _ = ImageList_Destroy(ui.row_size);
            let _ = DeleteObject(ui.font);
            let _ = DeleteObject(ui.title_font);
            let _ = DeleteObject(ui.background);
        }
        _ => return DefWindowProcW(window, message, wparam, lparam),
    }
    LRESULT(0)
}

#[cfg(test)]
pub(super) fn show_fixture(dark: bool, scale: f32) -> HWND {
    show_with(dark);
    let ui = UI.get().unwrap();
    unsafe {
        let mut rect = RECT::default();
        let _ = GetWindowRect(ui.window, &mut rect);
        relayout(ui, rect, (96.0 * scale) as u32);
        SetWindowPos(ui.window, None, 25, 30, 0, 0, SWP_NOSIZE | SWP_NOZORDER).unwrap();
    }
    ui.window
}
