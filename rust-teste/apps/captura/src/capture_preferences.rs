//! Parâmetros da miniatura e da seleção na barra de captura.

use super::*;
use comum::windows::Win32::UI::Controls::EM_SETSEL;
use ctxmenu::Item;
use std::cell::Cell;
use std::collections::BTreeMap;

const CORNER: i32 = 600;
const SCALE: i32 = 610;
const DELAY: i32 = 620;
const CLOSE_BUTTON: i32 = 630;
const ASPECT: i32 = 640;
const SIZE: i32 = 650;
const LOUPE: i32 = 660;
pub(super) const CUSTOM_SIZE: i32 = 655;
const ASPECTS: [Option<f64>; 5] = [
    None,
    Some(1.0),
    Some(4.0 / 3.0),
    Some(16.0 / 9.0),
    Some(9.0 / 16.0),
];
const PRESETS: [(i32, i32); 5] = [
    (800, 600),
    (1280, 720),
    (1920, 1080),
    (1080, 1080),
    (1080, 1920),
];

#[derive(Clone, Copy)]
pub(super) struct Preferences {
    corner: usize,
    scale: usize,
    delay: usize,
    pub close_button: bool,
    aspect: usize,
    pub loupe: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            corner: 3,
            scale: 1,
            delay: 0,
            close_button: true,
            aspect: 0,
            loupe: false,
        }
    }
}

impl Preferences {
    pub fn read(&mut self, key: &str, value: &str) {
        let Ok(value) = value.trim().parse::<usize>() else {
            return;
        };
        match key {
            "miniatura_canto" => self.corner = value.min(3),
            "miniatura_tamanho" => self.scale = value.min(2),
            "miniatura_prazo" => self.delay = value.min(3),
            "miniatura_fechar" => self.close_button = value != 0,
            "selecao_proporcao" => self.aspect = value.min(4),
            "selecao_lupa" => self.loupe = value != 0,
            _ => {}
        }
    }

    pub fn save(self, settings: &mut BTreeMap<String, String>) {
        for (key, value) in [
            ("miniatura_canto", self.corner),
            ("miniatura_tamanho", self.scale),
            ("miniatura_prazo", self.delay),
            ("miniatura_fechar", self.close_button as usize),
            ("selecao_proporcao", self.aspect),
            ("selecao_lupa", self.loupe as usize),
        ] {
            settings.insert(key.into(), value.to_string());
        }
    }

    pub fn menus(self, selection_available: bool, recording: bool) -> Vec<Item> {
        let choices = |labels: Vec<String>, first, active| {
            labels
                .into_iter()
                .enumerate()
                .map(|(index, name)| Item::new(name, first + index as i32).checked(index == active))
                .collect()
        };
        let trans = localized;
        let mut items = Vec::new();
        if !recording {
            items.push(
                Item::new(
                    trans(
                        "Miniatura flutuante",
                        "Floating Thumbnail",
                        "Miniature flottante",
                    ),
                    0,
                )
                .sub(vec![
                    Item::new(
                        trans("Canto da tela", "Screen Corner", "Coin de l’écran"),
                        0,
                    )
                    .sub(choices(
                        vec![
                            trans("Superior esquerdo", "Top Left", "En haut à gauche"),
                            trans("Superior direito", "Top Right", "En haut à droite"),
                            trans("Inferior esquerdo", "Bottom Left", "En bas à gauche"),
                            trans("Inferior direito", "Bottom Right", "En bas à droite"),
                        ],
                        CORNER,
                        self.corner,
                    )),
                    Item::new(
                        trans(
                            "Tamanho da miniatura",
                            "Thumbnail Size",
                            "Taille de la miniature",
                        ),
                        0,
                    )
                    .sub(choices(
                        vec![
                            trans("Pequena", "Small", "Petite"),
                            trans("Média", "Medium", "Moyenne"),
                            trans("Grande", "Large", "Grande"),
                        ],
                        SCALE,
                        self.scale,
                    )),
                    Item::new(trans("Fechar após", "Dismiss After", "Fermer après"), 0).sub(
                        choices(
                            vec![
                                "5 s".into(),
                                "10 s".into(),
                                "20 s".into(),
                                trans("Somente manualmente", "Only Manually", "Manuellement"),
                            ],
                            DELAY,
                            self.delay,
                        ),
                    ),
                    Item::new(
                        trans(
                            "Mostrar botão de fechar",
                            "Show Close Button",
                            "Afficher le bouton de fermeture",
                        ),
                        CLOSE_BUTTON,
                    )
                    .checked(self.close_button),
                ]),
            );
        }
        items.push(
            Item::new(trans("Seleção", "Selection", "Sélection"), 0).sub(vec![
                Item::new(trans("Proporção", "Aspect Ratio", "Format"), 0).sub(choices(
                    vec![
                        trans("Livre", "Free", "Libre"),
                        "1:1".into(),
                        "4:3".into(),
                        "16:9".into(),
                        "9:16".into(),
                    ],
                    ASPECT,
                    self.aspect,
                )),
                Item::new(
                    trans(
                        "Dimensões em pixels",
                        "Pixel Dimensions",
                        "Dimensions en pixels",
                    ),
                    0,
                )
                .sub({
                    let mut sizes: Vec<_> = PRESETS
                        .into_iter()
                        .enumerate()
                        .map(|(index, (width, height))| {
                            Item::new(format!("{width} × {height}"), SIZE + index as i32)
                        })
                        .collect();
                    sizes.extend([
                        Item::sep(),
                        Item::new(
                            trans(
                                "Dimensões personalizadas…",
                                "Custom Dimensions…",
                                "Dimensions personnalisées…",
                            ),
                            CUSTOM_SIZE,
                        ),
                    ]);
                    sizes
                })
                .disabled(!selection_available),
                Item::new(
                    trans("Mostrar lupa", "Show Magnifier", "Afficher la loupe"),
                    LOUPE,
                )
                .checked(self.loupe),
            ]),
        );
        items
    }

    pub fn apply_menu(&mut self, id: i32, selection: &mut RECT, bounds: RECT) -> bool {
        match id {
            CORNER..=603 => self.corner = (id - CORNER) as usize,
            SCALE..=612 => self.scale = (id - SCALE) as usize,
            DELAY..=623 => self.delay = (id - DELAY) as usize,
            CLOSE_BUTTON => self.close_button = !self.close_button,
            ASPECT..=644 => {
                self.aspect = (id - ASPECT) as usize;
                let anchor = POINT {
                    x: selection.left,
                    y: selection.top,
                };
                let cursor = POINT {
                    x: selection.right,
                    y: selection.bottom,
                };
                let updated = self.drag(anchor, cursor, false, bounds);
                if updated.right - updated.left >= 4 && updated.bottom - updated.top >= 4 {
                    *selection = updated;
                }
            }
            SIZE..=654 => {
                let (width, height) = PRESETS[(id - SIZE) as usize];
                *selection = dimensions(*selection, bounds, width, height);
                self.aspect = ASPECTS
                    .iter()
                    .position(|aspect| {
                        aspect.is_some_and(|ratio| {
                            (ratio - f64::from(width) / f64::from(height)).abs() < 0.0001
                        })
                    })
                    .unwrap_or(0);
            }
            LOUPE => self.loupe = !self.loupe,
            _ => return false,
        }
        true
    }

    pub fn duration(self) -> f64 {
        [5_000.0, 10_000.0, 20_000.0, f64::INFINITY][self.delay]
    }

    pub fn thumbnail_size(self) -> f32 {
        [0.78, 1.0, 1.38][self.scale]
    }

    pub fn thumbnail_origin(
        self,
        work: RECT,
        gap: i32,
        margin: i32,
        width: i32,
        height: i32,
    ) -> (POINT, f32) {
        let left = self.corner % 2 == 0;
        let top = self.corner < 2;
        (
            POINT {
                x: if left {
                    work.left + gap - margin
                } else {
                    work.right - gap - margin - width
                },
                y: if top {
                    work.top + gap - margin
                } else {
                    work.bottom - gap - margin - height
                },
            },
            if left { -1.0 } else { 1.0 },
        )
    }

    pub fn drag(self, anchor: POINT, cursor: POINT, center: bool, bounds: RECT) -> RECT {
        let dx = cursor.x - anchor.x;
        let dy = cursor.y - anchor.y;
        let xdir = if dx < 0 { -1 } else { 1 };
        let ydir = if dy < 0 { -1 } else { 1 };
        let max_width = if center {
            (anchor.x - bounds.left).min(bounds.right - anchor.x)
        } else if xdir > 0 {
            bounds.right - anchor.x
        } else {
            anchor.x - bounds.left
        };
        let max_height = if center {
            (anchor.y - bounds.top).min(bounds.bottom - anchor.y)
        } else if ydir > 0 {
            bounds.bottom - anchor.y
        } else {
            anchor.y - bounds.top
        };
        let (width, height) = fit_size(
            dx.abs(),
            dy.abs(),
            max_width.max(0),
            max_height.max(0),
            ASPECTS[self.aspect],
        );
        let (dx, dy) = (width * xdir, height * ydir);
        let from = if center {
            POINT {
                x: anchor.x - dx,
                y: anchor.y - dy,
            }
        } else {
            anchor
        };
        norm(
            from,
            POINT {
                x: anchor.x + dx,
                y: anchor.y + dy,
            },
        )
    }

    pub fn resize(self, rect: RECT, handle: i32, bounds: RECT) -> RECT {
        let Some(ratio) = ASPECTS[self.aspect] else {
            return rect;
        };
        let mut width = rect.right - rect.left;
        let mut height = rect.bottom - rect.top;
        if matches!(handle, 1 | 5) {
            width = (f64::from(height) * ratio).round() as i32;
        } else if matches!(handle, 3 | 7) {
            height = (f64::from(width) / ratio).round() as i32;
        }
        let (width, height) = fit_size(
            width,
            height,
            bounds.right - bounds.left,
            bounds.bottom - bounds.top,
            Some(ratio),
        );
        let x = if matches!(handle, 0 | 6 | 7) {
            rect.right - width
        } else if matches!(handle, 1 | 5) {
            (rect.left + rect.right - width) / 2
        } else {
            rect.left
        }
        .clamp(bounds.left, bounds.right - width);
        let y = if matches!(handle, 0..=2) {
            rect.bottom - height
        } else if matches!(handle, 3 | 7) {
            (rect.top + rect.bottom - height) / 2
        } else {
            rect.top
        }
        .clamp(bounds.top, bounds.bottom - height);
        RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        }
    }

    pub fn custom_size(&mut self, parent: HWND, selection: RECT, bounds: RECT) -> Option<RECT> {
        let (width, height) = prompt_size(parent, selection, bounds)?;
        self.aspect = ASPECTS
            .iter()
            .position(|aspect| {
                aspect.is_some_and(|ratio| {
                    (ratio - f64::from(width) / f64::from(height)).abs() < 0.0001
                })
            })
            .unwrap_or(0);
        Some(dimensions(selection, bounds, width, height))
    }
}

fn fit_size(
    width: i32,
    height: i32,
    max_width: i32,
    max_height: i32,
    ratio: Option<f64>,
) -> (i32, i32) {
    let Some(ratio) = ratio else {
        return (width.min(max_width), height.min(max_height));
    };
    let width = f64::from(width)
        .max(f64::from(height) * ratio)
        .min(f64::from(max_width))
        .min(f64::from(max_height) * ratio);
    (width.round() as i32, (width / ratio).round() as i32)
}

fn dimensions(previous: RECT, bounds: RECT, width: i32, height: i32) -> RECT {
    let (width, height) = fit_size(
        width,
        height,
        bounds.right - bounds.left,
        bounds.bottom - bounds.top,
        Some(f64::from(width) / f64::from(height)),
    );
    let left =
        ((previous.left + previous.right - width) / 2).clamp(bounds.left, bounds.right - width);
    let top =
        ((previous.top + previous.bottom - height) / 2).clamp(bounds.top, bounds.bottom - height);
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

thread_local! {
    static PROMPT: Cell<Option<SizePrompt>> = const { Cell::new(None) };
    static DIMENSIONS: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
}
#[derive(Clone, Copy)]
struct SizePrompt {
    max_width: i32,
    max_height: i32,
}

pub(super) fn prompting() -> bool {
    PROMPT.get().is_some()
}

fn prompt_size(parent: HWND, selection: RECT, bounds: RECT) -> Option<(i32, i32)> {
    const CLASS: PCWSTR = w!("WacOSCaptureDimensions");
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(prompt_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as isize as *mut c_void),
            ..Default::default()
        });
        let dpi = GetDpiForWindow(parent).max(96);
        let px = |value: i32| value * dpi as i32 / 96;
        let style = WS_CAPTION | WS_SYSMENU | WS_POPUP;
        let ex = WS_EX_CONTROLPARENT | WS_EX_DLGMODALFRAME;
        let mut size = RECT {
            right: px(360),
            bottom: px(152),
            ..Default::default()
        };
        let _ = AdjustWindowRectExForDpi(&mut size, style, false, ex, dpi);
        let (width, height) = (size.right - size.left, size.bottom - size.top);
        let mut owner = RECT::default();
        let _ = GetWindowRect(parent, &mut owner);
        let title = wz(&localized(
            "Dimensões personalizadas",
            "Custom Dimensions",
            "Dimensions personnalisées",
        ));
        let window = CreateWindowExW(
            ex,
            CLASS,
            pc(&title),
            style,
            (owner.left + owner.right - width) / 2,
            (owner.top + owner.bottom - height) / 2,
            width,
            height,
            parent,
            None,
            instance,
            None,
        )
        .ok()?;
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
        let font = comum::app2d::gdi_font(
            &comum::app2d::family(),
            metrics.lfMessageFont.lfHeight,
            FONT_WEIGHT(metrics.lfMessageFont.lfWeight as u32),
            CLEARTYPE_QUALITY,
        );
        let child = |class, label: &str, id: usize, style, ex, rect: [i32; 4]| {
            let [x, y, width, height] = rect.map(px);
            let control = CreateWindowExW(
                ex,
                class,
                pc(&wz(label)),
                WS_CHILD | WS_VISIBLE | style,
                x,
                y,
                width,
                height,
                window,
                HMENU(id as *mut _),
                instance,
                None,
            )
            .unwrap_or_default();
            SendMessageW(control, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(0));
            control
        };
        let static_text = |label: &str, rect| {
            child(
                w!("STATIC"),
                label,
                0,
                WINDOW_STYLE(0),
                WINDOW_EX_STYLE(0),
                rect,
            )
        };
        static_text(
            &localized("Largura (px)", "Width (px)", "Largeur (px)"),
            [20, 23, 105, 23],
        );
        let width_field = child(
            w!("EDIT"),
            &(selection.right - selection.left).max(4).to_string(),
            101,
            WS_TABSTOP | WINDOW_STYLE(ES_NUMBER as u32 | ES_AUTOHSCROLL as u32),
            WS_EX_CLIENTEDGE,
            [138, 19, 201, 26],
        );
        static_text(
            &localized("Altura (px)", "Height (px)", "Hauteur (px)"),
            [20, 62, 105, 23],
        );
        child(
            w!("EDIT"),
            &(selection.bottom - selection.top).max(4).to_string(),
            102,
            WS_TABSTOP | WINDOW_STYLE(ES_NUMBER as u32 | ES_AUTOHSCROLL as u32),
            WS_EX_CLIENTEDGE,
            [138, 58, 201, 26],
        );
        child(
            w!("BUTTON"),
            &tr("Cancelar"),
            IDCANCEL.0 as usize,
            WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            [138, 103, 94, 30],
        );
        child(
            w!("BUTTON"),
            &localized("Aplicar", "Apply", "Appliquer"),
            IDOK.0 as usize,
            WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            WINDOW_EX_STYLE(0),
            [244, 103, 95, 30],
        );
        DIMENSIONS.set(None);
        PROMPT.set(Some(SizePrompt {
            max_width: bounds.right - bounds.left,
            max_height: bounds.bottom - bounds.top,
        }));
        let _ = EnableWindow(parent, false);
        let _ = ShowWindow(window, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(window);
        let _ = SetFocus(width_field);
        SendMessageW(width_field, EM_SETSEL, WPARAM(0), LPARAM(-1));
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
        if IsWindow(window).as_bool() {
            let _ = DestroyWindow(window);
        }
        PROMPT.set(None);
        let _ = EnableWindow(parent, true);
        let _ = SetForegroundWindow(parent);
        let _ = DeleteObject(font);
        DIMENSIONS.take()
    }
}

unsafe extern "system" fn prompt_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let command = (wparam.0 & 0xFFFF) as i32;
    if message == WM_COMMAND && command == IDOK.0 {
        if let Some(size) = PROMPT.get() {
            let (mut width_ok, mut height_ok) = (FALSE, FALSE);
            let width = GetDlgItemInt(window, 101, Some(&mut width_ok), false) as i32;
            let height = GetDlgItemInt(window, 102, Some(&mut height_ok), false) as i32;
            if width_ok.as_bool()
                && height_ok.as_bool()
                && (4..=size.max_width).contains(&width)
                && (4..=size.max_height).contains(&height)
            {
                DIMENSIONS.set(Some((width, height)));
                let _ = DestroyWindow(window);
            } else {
                let message = localized(
                    "Digite dimensões que caibam na área de trabalho.",
                    "Enter dimensions that fit within the desktop.",
                    "Saisissez des dimensions qui tiennent sur le bureau.",
                );
                MessageBoxW(
                    window,
                    pc(&wz(&message)),
                    w!("WacOS Capture"),
                    MB_ICONINFORMATION,
                );
            }
        }
        return LRESULT(0);
    }
    if message == WM_CLOSE || message == WM_COMMAND && command == IDCANCEL.0 {
        let _ = DestroyWindow(window);
        return LRESULT(0);
    }
    DefWindowProcW(window, message, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESKTOP: RECT = RECT {
        left: -1920,
        top: 0,
        right: 3840,
        bottom: 2160,
    };

    #[test]
    fn custom_dimensions_stay_exact_within_a_multiple_monitor_desktop() {
        let current = RECT {
            left: 3500,
            top: 1900,
            right: 3800,
            bottom: 2150,
        };
        let selection = dimensions(current, DESKTOP, 1281, 721);
        assert_eq!(selection.right - selection.left, 1281);
        assert_eq!(selection.bottom - selection.top, 721);
        assert_eq!(
            (selection.right, selection.bottom),
            (DESKTOP.right, DESKTOP.bottom)
        );
    }

    #[test]
    fn region_drag_keeps_its_ratio_when_dragged_from_the_center_or_toward_an_edge() {
        let prefs = Preferences {
            aspect: 3,
            ..Default::default()
        };
        let anchor = POINT { x: 1200, y: 1200 };
        let cursor = POINT { x: 900, y: 1600 };
        let selection = prefs.drag(anchor, cursor, true, DESKTOP);
        assert_eq!(selection.left + selection.right, anchor.x * 2);
        assert_eq!(selection.top + selection.bottom, anchor.y * 2);
        assert!(
            ((selection.right - selection.left) as f64 / (selection.bottom - selection.top) as f64
                - 16.0 / 9.0)
                .abs()
                < 0.003
        );
        let edge = prefs.drag(
            POINT { x: 3650, y: 2000 },
            POINT { x: 3800, y: 2150 },
            false,
            DESKTOP,
        );
        assert_eq!(edge.right, DESKTOP.right);
        assert!(edge.bottom <= DESKTOP.bottom);
    }

    #[test]
    fn thumbnail_coordinates_use_work_area_corner_and_allow_manual_dismissal() {
        let mut prefs = Preferences {
            corner: 0,
            delay: 3,
            ..Default::default()
        };
        let (point, side) = prefs.thumbnail_origin(DESKTOP, 8, 24, 330, 200);
        assert_eq!(point, POINT { x: -1936, y: -16 });
        assert_eq!(side, -1.0);
        assert_eq!(prefs.duration(), f64::INFINITY);
        prefs.corner = 3;
        let (point, side) = prefs.thumbnail_origin(DESKTOP, 8, 24, 330, 200);
        assert_eq!(point, POINT { x: 3478, y: 1928 });
        assert_eq!(side, 1.0);
    }
}
