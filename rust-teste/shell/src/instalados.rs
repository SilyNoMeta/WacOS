//! instalados.cpp: programas instalados ou removidos: o Spotlight e o Launchpad releem a lista de apps sozinhos. Vigia
//! as pastas do Menu Iniciar (a do usuário e a de todos) e o registro dos pacotes da Store; mudanças em sequência
//! esperam 3 s de calma (no máximo 30 s), e uma segunda leitura 15 s depois pega a pasta Aplicativos já em dia.

use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Storage::FileSystem::*;
use comum::windows::Win32::System::Registry::*;
use comum::windows::Win32::System::SystemInformation::GetTickCount64;
use comum::windows::Win32::System::Threading::*;
use comum::windows::Win32::UI::Shell::*;
use comum::*;

use crate::{launchpad, log, menubar, shell, spotlight};

const STORE_KEY: &str = "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel\\Repository\\Packages";

fn rescan() {
    crate::indice::installed_changed();
    spotlight::rescan();
    launchpad::rescan();
}
fn watch() {
    unsafe {
        let filtro = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE;
        let mut dirs: Vec<HANDLE> = Vec::new();
        for d in [menubar::known_folder(&FOLDERID_Programs), menubar::known_folder(&FOLDERID_CommonPrograms)] {
            if d.is_empty() {
                continue;
            }
            match FindFirstChangeNotificationW(pc(&wz(&d)), true, filtro) {
                Ok(h) => dirs.push(h),
                Err(e) => log!("instalados: não deu para vigiar {d} ({e})"),
            }
        }
        let mut store = HKEY::default();
        let mut store_ev = HANDLE::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, pc(&wz(STORE_KEY)), 0, KEY_NOTIFY, &mut store).is_ok() {
            store_ev = CreateEventW(None, false, false, None).unwrap_or_default();
            if RegNotifyChangeKeyValue(store, true, REG_NOTIFY_CHANGE_NAME, store_ev, true).is_err() {
                let _ = CloseHandle(store_ev);
                store_ev = HANDLE::default();
            }
        }
        let mut all = dirs.clone();
        if !store_ev.is_invalid() {
            all.push(store_ev);
        }
        log!("instalados: vigiando {} pastas do Menu Iniciar{}", dirs.len(), if store_ev.is_invalid() { "" } else { " e os apps da Store" });
        if all.is_empty() {
            return;
        }
        let rearm = |i: usize| {
            if i < dirs.len() {
                let _ = FindNextChangeNotification(dirs[i]);
            } else {
                let _ = RegNotifyChangeKeyValue(store, true, REG_NOTIFY_CHANGE_NAME, store_ev, true);
            }
        };
        let mut confirm = false;
        loop {
            let w = WaitForMultipleObjects(&all, false, if confirm { 15000 } else { INFINITE });
            if w == WAIT_TIMEOUT {
                confirm = false;
                rescan();
                continue;
            }
            let i = w.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
            if i >= all.len() {
                log!("instalados: espera falhou");
                return;
            }
            rearm(i);
            // um instalador mexe em vários atalhos seguidos: espera 3 s sem mudanças (no máximo 30 s)
            let first = GetTickCount64();
            loop {
                let more = WaitForMultipleObjects(&all, false, 3000);
                if more == WAIT_TIMEOUT || GetTickCount64() - first > 30000 {
                    break;
                }
                let j = more.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
                if j < all.len() {
                    rearm(j);
                } else {
                    break;
                }
            }
            log!("instalados: a lista de programas mudou; Spotlight e Launchpad releem os apps");
            rescan();
            confirm = true;
        }
    }
}
pub fn start() {
    if !shell::foto() {
        std::thread::spawn(watch);
    }
}
