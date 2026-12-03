use crate::{center, in_rc, localized, recording::Source};
use comum::windows::core::w;
use comum::windows::Win32::Foundation::{COLORREF, HWND, RECT};
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetForegroundWindow, GetWindowRect, GA_ROOT,
};
use std::collections::BTreeSet;

const CTRL: u8 = 1;
const ALT: u8 = 2;
const SHIFT: u8 = 4;
const WIN: u8 = 8;
const CAPTION_TIME: i64 = 12_000_000;

pub(super) struct Caption {
    bitmap: Surface,
    previous: BTreeSet<u16>,
    caption: String,
    until: i64,
    ready: bool,
}

impl Caption {
    pub(super) fn new(width: usize, height: usize) -> Option<Self> {
        if width < 100 || height < 65 {
            return None;
        }
        let w = (width / 3).clamp(92, 520);
        let h = (height / 18).clamp(22, 72);
        Some(Self {
            bitmap: Surface::new(w, h)?,
            previous: BTreeSet::new(),
            caption: String::new(),
            until: 0,
            ready: false,
        })
    }

    pub(super) fn clear(&mut self) {
        self.ready = false;
        self.caption.clear();
        self.previous.clear();
        self.until = 0;
    }

    pub(super) fn draw(
        &mut self,
        frame: &mut [u8],
        (width, height): (usize, usize),
        source: Source,
        at: i64,
    ) {
        if !inside_foreground(source) {
            self.clear();
            return;
        }
        let down = |key: u16| unsafe { GetAsyncKeyState(i32::from(key)) < 0 };
        let mods = u8::from(down(VK_CONTROL.0)) * CTRL
            | u8::from(down(VK_MENU.0)) * ALT
            | u8::from(down(VK_SHIFT.0)) * SHIFT
            | u8::from(down(VK_LWIN.0) || down(VK_RWIN.0)) * WIN;
        let modifier_shortcut = mods & (CTRL | ALT | WIN) != 0 && !down(VK_RMENU.0);
        let held: BTreeSet<u16> = if modifier_shortcut {
            KEY_CODES
                .iter()
                .copied()
                .chain(0x30..=0x39)
                .chain(0x41..=0x5a)
                .chain(VK_F1.0..=VK_F12.0)
                .filter(|key| down(*key))
                .collect()
        } else {
            BTreeSet::new()
        };
        if self.ready {
            if let Some(key) = held.difference(&self.previous).next() {
                if let Some(label) = shortcut_label(mods, *key) {
                    if self.caption != label {
                        self.bitmap.paint(&label);
                        self.caption = label;
                    }
                    self.until = at + CAPTION_TIME;
                }
            }
        }
        self.ready = true;
        self.previous = held;
        if at < self.until && !self.caption.is_empty() {
            self.bitmap.draw(frame, width, height);
        }
    }
}

const KEY_CODES: &[u16] = &[
    VK_TAB.0,
    VK_RETURN.0,
    VK_ESCAPE.0,
    VK_SPACE.0,
    VK_BACK.0,
    VK_DELETE.0,
    VK_LEFT.0,
    VK_RIGHT.0,
    VK_UP.0,
    VK_DOWN.0,
    VK_HOME.0,
    VK_END.0,
];

fn shortcut_label(mods: u8, key: u16) -> Option<String> {
    if mods & (CTRL | ALT | WIN) == 0 {
        return None;
    }
    let text = match key {
        0x30..=0x39 | 0x41..=0x5a => char::from_u32(u32::from(key))?.to_string(),
        key if (VK_F1.0..=VK_F12.0).contains(&key) => format!("F{}", key - VK_F1.0 + 1),
        key => match VIRTUAL_KEY(key) {
            VK_TAB => "Tab".into(),
            VK_RETURN => localized("Enter", "Enter", "Entrée"),
            VK_ESCAPE => localized("Esc", "Esc", "Échap"),
            VK_SPACE => localized("Espaço", "Space", "Espace"),
            VK_BACK => "⌫".into(),
            VK_DELETE => localized("Del", "Del", "Suppr"),
            VK_LEFT => "←".into(),
            VK_RIGHT => "→".into(),
            VK_UP => "↑".into(),
            VK_DOWN => "↓".into(),
            VK_HOME => localized("Início", "Home", "Début"),
            VK_END => localized("Fim", "End", "Fin"),
            _ => return None,
        },
    };
    let mut keys = Vec::new();
    for (flag, label) in [
        (CTRL, "Ctrl".to_string()),
        (ALT, "Alt".to_string()),
        (SHIFT, localized("Shift", "Shift", "Maj")),
        (WIN, "Win".to_string()),
    ] {
        if mods & flag != 0 {
            keys.push(label);
        }
    }
    keys.push(text);
    Some(keys.join(" + "))
}

fn inside_foreground(source: Source) -> bool {
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground.is_invalid() {
            return false;
        }
        let root = GetAncestor(foreground, GA_ROOT);
        match source {
            Source::Window { handle, .. } => root == HWND(handle as *mut _),
            #[cfg(test)]
            Source::Fixture(_) => false,
            Source::Screen(bounds) => {
                let mut rect = RECT::default();
                GetWindowRect(root, &mut rect).is_ok() && in_rc(&bounds, center(&rect))
            }
        }
    }
}

struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    font: HFONT,
    data: *mut u8,
    width: usize,
    height: usize,
}

impl Surface {
    fn new(width: usize, height: usize) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: height as i32,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut data = std::ptr::null_mut();
            let Ok(bitmap) = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut data, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            let previous = SelectObject(dc, bitmap);
            let font = CreateFontW(
                -(height as i32 * 46 / 100),
                0,
                0,
                0,
                FW_SEMIBOLD.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                0,
                0,
                ANTIALIASED_QUALITY.0 as u32,
                0,
                w!("Segoe UI"),
            );
            Some(Self {
                dc,
                bitmap,
                previous,
                font,
                data: data.cast(),
                width,
                height,
            })
        }
    }

    fn paint(&mut self, label: &str) {
        unsafe {
            if self.data.is_null() {
                return;
            }
            std::ptr::write_bytes(self.data, 0, self.width * self.height * 4);
            let background = CreateSolidBrush(COLORREF(0x00232225));
            let original_brush = SelectObject(self.dc, background);
            let original_pen = SelectObject(self.dc, GetStockObject(NULL_PEN));
            let original_font = SelectObject(self.dc, self.font);
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: self.width as i32,
                bottom: self.height as i32,
            };
            let radius = self.height as i32 / 2;
            let _ = RoundRect(
                self.dc,
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                radius,
                radius,
            );
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, COLORREF(0x00ffffff));
            let mut text: Vec<u16> = label.encode_utf16().collect();
            DrawTextW(
                self.dc,
                &mut text,
                &mut rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(self.dc, original_font);
            SelectObject(self.dc, original_pen);
            SelectObject(self.dc, original_brush);
            let _ = DeleteObject(background);
            let _ = GdiFlush();
        }
    }

    fn draw(&self, pixels: &mut [u8], width: usize, height: usize) {
        if self.data.is_null() {
            return;
        }
        let data = unsafe { std::slice::from_raw_parts(self.data, self.width * self.height * 4) };
        let pad = (width.min(height) / 25).min((width - self.width).min(height - self.height));
        for (y, row) in data.chunks_exact(self.width * 4).enumerate() {
            let dst = ((y + pad) * width + pad) * 4;
            for (out, pixel) in pixels[dst..dst + row.len()]
                .chunks_exact_mut(4)
                .zip(row.chunks_exact(4))
            {
                if pixel[..3] != [0; 3] {
                    out.copy_from_slice(pixel);
                }
            }
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.font);
            let _ = DeleteObject(self.bitmap);
            let _ = DeleteDC(self.dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_modified_shortcuts_generate_labels_and_the_overlay_uses_synthetic_text() {
        assert!(shortcut_label(0, b'A' as u16).is_none());
        assert!(shortcut_label(SHIFT, b'A' as u16).is_none());
        assert!(shortcut_label(CTRL, 0xff).is_none());
        assert_eq!(
            shortcut_label(CTRL, b'A' as u16).as_deref(),
            Some("Ctrl + A")
        );
        let mut bitmap = Surface::new(130, 32).unwrap();
        bitmap.paint("Ctrl + A");
        let mut synthetic = vec![3; 400 * 300 * 4];
        bitmap.draw(&mut synthetic, 400, 300);
        assert!(synthetic
            .chunks_exact(4)
            .any(|p| p[0] > 220 && p[1] > 220 && p[2] > 220));
        assert_eq!(synthetic[..4], [3; 4]);
    }
}
