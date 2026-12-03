//! mesas.cpp: as Mesas (áreas de trabalho virtuais do Windows) sem atalhos de teclado, pela interface interna do Explorer
//! (IVirtualDesktopManagerInternal, Windows 11 24H2/25H2). Antes de usar ela é conferida contra o registro (mesmo número e
//! mesmos IDs); se não bater, as funções devolvem false e quem chamou usa os atalhos (Win+Ctrl+setas/D/F4).
#![allow(dead_code, non_snake_case)]

use std::ffi::c_void;

use comum::windows::core::*;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::System::Com::*;
use comum::windows::Win32::System::Registry::*;
use comum::windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use comum::windows::Win32::System::SystemInformation::GetTickCount64;
use comum::windows::Win32::System::Threading::GetCurrentProcessId;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::Shell::Common::IObjectArray;
use comum::windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
use comum::windows::Win32::UI::WindowsAndMessaging::FindWindowW;

use crate::{log, mesa};

const CLSID_IMMERSIVE_SHELL: GUID = GUID::from_u128(0xC2F03A33_21F5_47FA_B4BB_156362A2F239);
const CLSID_VDM_INTERNAL: GUID = GUID::from_u128(0xC5E0CDCA_7B6E_41B2_9FC4_D93975CC467B);
const DESKTOP_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VirtualDesktops");

pub struct Desktop {
    pub id: GUID,
    pub name: String,
}

pub struct DesktopList {
    pub desktops: Vec<Desktop>,
    pub current: GUID,
}

pub fn list() -> Option<DesktopList> {
    if mesa::standalone() {
        return None;
    }
    let tray = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.ok()?;

    let mut ids = registry_ids();
    let current = if ids.is_empty() {
        // Explorer can leave VirtualDesktopIDs unset until a second desktop is created.
        // Poll the registry every second, but avoid a COM round trip each tick on this path.
        static FIRST: comum::Global<Option<(HWND, u64, Option<GUID>)>> = comum::Global::new(None);
        let now = unsafe { GetTickCount64() };
        let id = match *FIRST.get() {
            Some((window, at, id)) if window == tray && now - at < 10_000 => id,
            _ => {
                let id = iface::first_desktop();
                *FIRST.get() = Some((tray, now, id));
                id
            }
        }?;
        ids.push(id);
        id
    } else if ids.len() == 1 {
        ids[0]
    } else {
        registry_current(&ids).or_else(|| iface::current_desktop().filter(|id| ids.contains(id)))?
    };

    let desktops = ids.into_iter().enumerate().map(|(index, id)| {
        let subkey = comum::wz(&name_key(id));
        let name = registry_name(comum::pc(&subkey)).unwrap_or_else(|| format!("{}{}", comum::tr("Mesa "), index + 1));
        Desktop { id, name }
    }).collect();
    Some(DesktopList { desktops, current })
}

fn name_key(id: GUID) -> String {
    format!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VirtualDesktops\\Desktops\\{{{id:?}}}")
}

fn registry_name(subkey: PCWSTR) -> Option<String> {
    unsafe {
        let mut bytes = 0;
        RegGetValueW(HKEY_CURRENT_USER, subkey, w!("Name"), RRF_RT_REG_SZ, None, None, Some(&mut bytes)).ok().ok()?;
        let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
        RegGetValueW(HKEY_CURRENT_USER, subkey, w!("Name"), RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr().cast()), Some(&mut bytes)).ok().ok()?;
        let name = comum::from_w(&buffer);
        (!name.trim().is_empty()).then_some(name)
    }
}

fn registry_guids(subkey: PCWSTR, value: PCWSTR) -> Option<Vec<GUID>> {
    unsafe {
        let mut size = 0;
        RegGetValueW(HKEY_CURRENT_USER, subkey, value, RRF_RT_REG_BINARY, None, None, Some(&mut size)).ok().ok()?;
        let mut bytes = vec![0; size as usize];
        RegGetValueW(HKEY_CURRENT_USER, subkey, value, RRF_RT_REG_BINARY, None, Some(bytes.as_mut_ptr().cast()), Some(&mut size)).ok().ok()?;
        let bytes = bytes.get(..size as usize)?;
        if bytes.len() % 16 != 0 {
            return None;
        }
        Some(bytes.chunks_exact(16).map(guid_from_registry).collect())
    }
}

fn guid_from_registry(bytes: &[u8]) -> GUID {
    GUID::from_values(
        u32::from_le_bytes(bytes[..4].try_into().unwrap()),
        u16::from_le_bytes(bytes[4..6].try_into().unwrap()),
        u16::from_le_bytes(bytes[6..8].try_into().unwrap()),
        bytes[8..16].try_into().unwrap(),
    )
}

fn registry_ids() -> Vec<GUID> {
    registry_guids(DESKTOP_KEY, w!("VirtualDesktopIDs")).unwrap_or_default()
}

fn registry_current(ordered: &[GUID]) -> Option<GUID> {
    let read = |key| registry_guids(key, w!("CurrentVirtualDesktop")).and_then(|ids| {
        (ids.len() == 1).then(|| ids[0]).filter(|id| ordered.contains(id))
    });
    if let Some(id) = read(DESKTOP_KEY) {
        return Some(id);
    }
    let mut session = 0;
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.ok()?;
    let key = comum::wz(&format!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\SessionInfo\\{session}\\VirtualDesktops"));
    read(comum::pc(&key))
}

/// Resolve the menu selection again by GUID, since Explorer can reorder desktops while the menu is open.
pub fn switch_to(id: GUID) -> bool {
    if mesa::standalone() || unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.is_err() {
        return false;
    }

    if iface::switch_to_id(id) {
        return true;
    }

    // Older builds use the OS shortcuts only when both GUIDs are in Explorer's fresh ordered list.
    let ids = registry_ids();
    let Some(current) = registry_current(&ids) else { return false };
    let Some(from) = ids.iter().position(|&id| id == current) else { return false };
    let Some(to) = ids.iter().position(|&desktop| desktop == id) else { return false };
    if from == to {
        return true;
    }
    if [VK_LWIN, VK_RWIN, VK_MENU, VK_SHIFT, VK_CONTROL].into_iter().any(|key| unsafe { GetAsyncKeyState(key.0 as i32) } < 0) {
        return false;
    }
    let key = if from < to { VK_RIGHT } else { VK_LEFT };
    crate::missioncontrol::win_ctrl_steps(key, from.abs_diff(to))
}

mod iface {
    use super::*;
    #[windows_core::interface("3F07F4BE-B107-441A-AF0F-39D82529072C")]
    pub unsafe trait IVD: IUnknown {
        fn IsViewVisible(&self, view: *mut c_void, visible: *mut BOOL) -> HRESULT;
        fn GetID(&self, id: *mut GUID) -> HRESULT;
    }
    #[windows_core::interface("53F5CA0B-158F-4124-900C-057158060B27")]
    pub unsafe trait IVDMI: IUnknown {
        fn GetCount(&self, count: *mut u32) -> HRESULT;
        fn MoveViewToDesktop(&self, view: *mut c_void, d: *mut c_void) -> HRESULT;
        fn CanViewMoveDesktops(&self, view: *mut c_void, can: *mut BOOL) -> HRESULT;
        fn GetCurrentDesktop(&self, d: *mut *mut c_void) -> HRESULT;
        fn GetDesktops(&self, arr: *mut *mut c_void) -> HRESULT;
        fn GetAdjacentDesktop(&self, from: *mut c_void, dir: i32, d: *mut *mut c_void) -> HRESULT;
        fn SwitchDesktop(&self, d: *mut c_void) -> HRESULT;
        fn SwitchDesktopAndMoveForegroundView(&self, d: *mut c_void) -> HRESULT;
        fn CreateDesktop(&self, d: *mut *mut c_void) -> HRESULT;
        fn MoveDesktop(&self, d: *mut c_void, index: i32) -> HRESULT;
        fn RemoveDesktop(&self, d: *mut c_void, fallback: *mut c_void) -> HRESULT;
    }
    /// a "vista" de uma janela (o que a interface das mesas move); IID estável do Windows 10 ao 11 25H2
    #[windows_core::interface("1841C6D7-4F9D-42C0-AF41-8747538F10E5")]
    pub unsafe trait IAVC: IUnknown {
        fn GetViews(&self, a: *mut *mut c_void) -> HRESULT;
        fn GetViewsByZOrder(&self, a: *mut *mut c_void) -> HRESULT;
        fn GetViewsByAppUserModelId(&self, id: PCWSTR, a: *mut *mut c_void) -> HRESULT;
        fn GetViewForHwnd(&self, h: HWND, view: *mut *mut c_void) -> HRESULT;
    }
    pub unsafe fn query<T: Interface>(sp: &IServiceProvider, service: &GUID) -> Option<T> {
        sp.QueryService::<T>(service).ok()
    }

fn service_provider() -> Option<IServiceProvider> {
    unsafe { CoCreateInstance(&CLSID_IMMERSIVE_SHELL, None, CLSCTX_LOCAL_SERVER).ok() }
}
/// a interface interna, conferida contra o registro; None se não der para confiar nela
fn open() -> Option<(IVDMI, Vec<IVD>)> {
    if mesa::standalone() {
        return None; // a interface é do Explorador: sem ele não há mesas virtuais
    }
    unsafe {
        let sp = service_provider()?;
        let m = query::<IVDMI>(&sp, &CLSID_VDM_INTERNAL)?;
        let reg = registry_ids();
        let mut n = 0u32;
        let mut desks = Vec::new();
        let mut arr: *mut c_void = std::ptr::null_mut();
        // PR #355: com uma Mesa só o Windows ainda não gravou a lista no registro (vazia): vale a que existe
        let primeira = reg.is_empty();
        let mut ok = m.GetCount(&mut n).is_ok() && n > 0 && n as usize == if primeira { 1 } else { reg.len() } && m.GetDesktops(&mut arr).is_ok() && !arr.is_null();
        if ok {
            let arr = IObjectArray::from_raw(arr);
            ok = arr.GetCount().ok() == Some(n);
            for i in 0..n {
                if !ok {
                    break;
                }
                let Ok(d) = arr.GetAt::<IVD>(i) else {
                    ok = false;
                    break;
                };
                let mut g = GUID::zeroed();
                if d.GetID(&mut g).is_err() || g == GUID::zeroed() || (!primeira && g != reg[i as usize]) {
                    ok = false;
                }
                desks.push(d);
            }
        }
        if !ok {
            return None;
        }
        Some((m, desks))
    }
}
/// PR #355: vai para a Mesa onde a janela está (Exposé do app escolhendo uma janela de outra Mesa)
pub fn switch_to_window(h: HWND) -> bool {
    let id = unsafe { CoCreateInstance::<_, IVirtualDesktopManager>(&VirtualDesktopManager, None, CLSCTX_ALL).ok().and_then(|v| v.GetWindowDesktopId(h).ok()) };
    let Some(id) = id.filter(|g| *g != GUID::zeroed()) else { return false };
    switch_to_id(id)
}
pub(super) fn switch_to_id(id: GUID) -> bool {
    let Some((m, d)) = open() else { return false };
    if get_current(&m) == Some(id) {
        return true;
    }
    for dk in &d {
        let mut g = GUID::zeroed();
        if unsafe { dk.GetID(&mut g).is_ok() } && g == id {
            return unsafe { m.SwitchDesktop(dk.as_raw()).is_ok() };
        }
    }
    false
}
fn get_current(manager: &IVDMI) -> Option<GUID> {
    let mut raw = std::ptr::null_mut();
    unsafe {
        manager.GetCurrentDesktop(&mut raw).ok().ok()?;
        if raw.is_null() {
            return None;
        }
        let desktop = IUnknown::from_raw(raw).cast::<IVD>().ok()?;
        let mut id = GUID::zeroed();
        desktop.GetID(&mut id).ok().ok()?;
        (id != GUID::zeroed()).then_some(id)
    }
}
pub(super) fn first_desktop() -> Option<GUID> {
    let (manager, desks) = open()?;
    (desks.len() == 1).then(|| get_current(&manager)).flatten()
}
pub(super) fn current_desktop() -> Option<GUID> {
    let (manager, _) = open()?;
    get_current(&manager)
}
pub fn switch(index: usize) -> bool {
    let Some((m, d)) = open() else { return false };
    index < d.len() && unsafe { m.SwitchDesktop(d[index].as_raw()).is_ok() }
}
pub fn create() -> bool {
    let Some((m, _)) = open() else { return false };
    let mut nd: *mut c_void = std::ptr::null_mut();
    let ok = unsafe { m.CreateDesktop(&mut nd).is_ok() } && !nd.is_null();
    if ok {
        unsafe { drop(IVD::from_raw(nd)) };
    }
    ok
}
pub fn move_window(h: HWND, index: usize) -> bool {
    let mut ok = false;
    if let Some((m, d)) = open() {
        if index < d.len() {
            unsafe {
                if let Some(c) = service_provider().and_then(|sp| query::<IAVC>(&sp, &IAVC::IID)) {
                    let mut view: *mut c_void = std::ptr::null_mut();
                    let hr = c.GetViewForHwnd(h, &mut view);
                    if hr.is_ok() && !view.is_null() {
                        let v = IUnknown::from_raw(view);
                        ok = m.MoveViewToDesktop(v.as_raw(), d[index].as_raw()).is_ok();
                    }
                    if !ok {
                        log!("mesas: mover janela falhou ({hr:?})");
                    }
                }
            }
        }
    }
    if !ok {
        // a API pública (só funciona com janelas do próprio Shell, mas não custa tentar)
        let ids = registry_ids();
        if index < ids.len() {
            if let Ok(vdm) = unsafe { CoCreateInstance::<_, IVirtualDesktopManager>(&VirtualDesktopManager, None, CLSCTX_ALL) } {
                ok = unsafe { vdm.MoveWindowToDesktop(h, &ids[index]).is_ok() };
            }
        }
    }
    ok
}
pub fn remove(index: usize) -> bool {
    let Some((m, d)) = open() else { return false };
    if index >= d.len() || d.len() < 2 {
        return false;
    }
    let fallback = &d[if index > 0 { index - 1 } else { 1 }]; // as janelas vão para a mesa vizinha, como no Mac
    unsafe { m.RemoveDesktop(d[index].as_raw(), fallback.as_raw()).is_ok() }
}
}
#[allow(unused_imports)] // nem todo uso passa por aqui
pub use iface::{create, move_window, remove, switch, switch_to_window};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_binary_guid_resolves_the_renamed_desktop_key() {
        let bytes = [0x67, 0x45, 0x23, 0x01, 0xAB, 0x89, 0xEF, 0xCD, 0xFE, 0xDC, 0xBA, 0x98, 0x76, 0x54, 0x32, 0x10];
        let guid = guid_from_registry(&bytes);
        assert_eq!(guid, GUID::from_u128(0x01234567_89AB_CDEF_FEDC_BA9876543210));
        assert!(name_key(guid).ends_with(r"\Desktops\{01234567-89AB-CDEF-FEDC-BA9876543210}"));
    }
}
