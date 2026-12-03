//! Presentation of the configured capture chords in the Shell and shortcut editor.

use crate::windows::Win32::UI::Input::KeyboardAndMouse::*;
use std::path::PathBuf;

fn localized(pt: &str, en: &str, fr: &str) -> String {
    if crate::idioma::current() == crate::idioma::FR {
        fr.to_owned()
    } else {
        crate::idioma::tr_pick(pt, en)
    }
}

pub fn settings_path() -> Option<PathBuf> {
    crate::ajustes::caminho_padrao().map(|path| path.with_file_name("captura-atalhos.txt"))
}

pub fn labels(modifiers: HOT_KEY_MODIFIERS, key: VIRTUAL_KEY) -> Vec<String> {
    let mut parts = Vec::new();
    for (flag, name) in [
        (MOD_CONTROL, "Ctrl"),
        (MOD_ALT, "Alt"),
        (MOD_SHIFT, "Shift"),
        (MOD_WIN, "Win"),
    ] {
        if modifiers.0 & flag.0 != 0 {
            parts.push(if flag == MOD_SHIFT {
                localized("Shift", "Shift", "Maj")
            } else {
                name.to_owned()
            });
        }
    }
    let key = key.0;
    let name = match key {
        0x30..=0x39 | 0x41..=0x5a => (key as u8 as char).to_string(),
        0x60..=0x69 => format!("{} {}", localized("Num", "Num", "Pavé"), key - 0x60),
        0x70..=0x87 => format!("F{}", key - 0x6f),
        _ => unsafe {
            let scan = MapVirtualKeyW(key as u32, MAPVK_VK_TO_VSC_EX);
            let mut buffer = [0; 64];
            let key_name_code = (((scan & 0xff) << 16) | (u32::from(scan > 0xff) << 24)) as i32;
            let len = GetKeyNameTextW(key_name_code, &mut buffer);
            if len > 0 {
                String::from_utf16_lossy(&buffer[..len as usize])
            } else {
                format!("0x{key:02X}")
            }
        },
    };
    parts.push(name);
    parts
}

pub fn primary_labels() -> [Vec<String>; 6] {
    let settings = settings_path().and_then(|path| crate::ajustes::ler(&path).ok());
    std::array::from_fn(|index| {
        let name = [
            "capturar_tela",
            "capturar_janela",
            "capturar_regiao",
            "gravar_tela",
            "gravar_janela",
            "gravar_regiao",
        ][index];
        let configured = settings.as_ref().and_then(|settings| settings.get(name));
        if configured.is_some_and(|value| value == "off") {
            return Vec::new();
        }
        let default_modifiers = if index < 3 {
            MOD_ALT
        } else {
            MOD_ALT | MOD_SHIFT
        };
        let default_key = VIRTUAL_KEY(b'1' as u16 + (index % 3) as u16);
        let (modifiers, key) = configured
            .and_then(|value| {
                let (modifiers, key) = value.split_once(',')?;
                Some((
                    HOT_KEY_MODIFIERS(modifiers.parse().ok()?),
                    VIRTUAL_KEY(key.parse().ok()?),
                ))
            })
            .unwrap_or((default_modifiers, default_key));
        labels(modifiers, key)
    })
}
