//! Verifica atualizações desta edição e versões do projeto de origem.
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::Mutex;

use comum::atualizacao::{self as updater, Conferencia, Estado};
use comum::windows::core::*;
use comum::windows::Data::Xml::Dom::XmlDocument;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::System::Registry::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use comum::*;

use crate::{log, shell};

const AUMID: &str = "WacOS.Atualizacao";
static TO: AtomicIsize = AtomicIsize::new(0);
static MSG: AtomicU32 = AtomicU32::new(0);

static INSTALANDO: AtomicBool = AtomicBool::new(false);
static ACHADO: Mutex<Option<Conferencia>> = Mutex::new(None);

fn checar() {
    if shell::setting("avisar_atualizacao", "1") == "0" && shell::setting("atualizacao_automatica", "0") == "0" {
        return;
    }
    let resultado = updater::conferir();
    if !resultado.erro.is_empty() {
        log!("atualização desta edição: {}", resultado.erro);
    }
    if !resultado.upstream_erro.is_empty() {
        log!("atualização do projeto de origem: {}", resultado.upstream_erro);
    }
    if !resultado.instalavel() && resultado.upstream != Estado::Disponivel {
        return;
    }
    *ACHADO.lock().unwrap() = Some(resultado);
    unsafe {
        let _ = PostMessageW(HWND(TO.load(Ordering::Relaxed) as *mut _), MSG.load(Ordering::Relaxed), WPARAM(0), LPARAM(0));
    }
}
fn registrar() {
    let key = format!("Software\\Classes\\AppUserModelId\\{AUMID}");
    unsafe {
        let mut k = HKEY::default();
        let mut disp = REG_CREATE_KEY_DISPOSITION(0);
        if RegCreateKeyExW(HKEY_CURRENT_USER, pc(&wz(&key)), 0, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut k, Some(&mut disp)).is_err() {
            return;
        }
        let set = |name: &str, v: &str| {
            let w_ = wz(v);
            let _ = RegSetValueExW(k, pc(&wz(name)), 0, REG_SZ, Some(std::slice::from_raw_parts(w_.as_ptr() as *const u8, w_.len() * 2)));
        };
        set("DisplayName", &tr("Ajustes do Sistema"));
        let icon = exe_dir().join("..").join("icones").join("tahoe").join("Settings.png");
        if icon.exists() {
            set("IconUri", &icon.to_string_lossy());
        }
        let _ = RegCloseKey(k);
        if disp == REG_CREATED_NEW_KEY {
            log!("registro: criada HKCU\\{key} (remetente do aviso de atualização)");
        }
    }
}
fn xml(t: &str) -> String {
    t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}
fn toast(launch: &str, title: &str, body: &str) -> Result<()> {
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(format!("<toast launch=\"{launch}\"><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>", xml(title), xml(body))))?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?.Show(&ToastNotification::CreateToastNotification(&doc)?)
}
pub fn start(msg_wnd: HWND) {
    if shell::foto() {
        return;
    }
    TO.store(msg_wnd.0 as isize, Ordering::Relaxed);
    MSG.store(unsafe { RegisterWindowMessageW(w!("ShellAtualizacaoDisponivel")) }, Ordering::Relaxed);
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(90)); // depois de entrar: não disputa a rede com o login
        loop {
            checar();
            std::thread::sleep(std::time::Duration::from_secs(6 * 3600));
        }
    });
}
/// outros avisos do próprio WacOS pelo mesmo remetente; clicar abre o Ajustes
pub fn avisar(title: &str, body: &str) {
    if shell::foto() {
        return;
    }
    registrar();
    match toast("aviso", title, body) {
        Ok(()) => log!("aviso do WacOS: {title}"),
        Err(e) => log!("aviso do WacOS: notificação recusada ({e})"),
    }
}
pub fn handle(m: u32) -> bool {
    let msg = MSG.load(Ordering::Relaxed);
    if msg == 0 || m != msg {
        return false;
    }
    let Some(resultado) = ACHADO.lock().unwrap().take() else {
        return true;
    };
    let avisar = shell::setting("avisar_atualizacao", "1") != "0";
    if avisar && resultado.upstream == Estado::Disponivel && !resultado.upstream_mais_recente.is_empty()
        && shell::setting("upstream_atualizacao_avisada", "") != resultado.upstream_mais_recente
    {
        registrar();
        let corpo = format!("{} {}", tr("Versão mais recente do projeto de origem"), resultado.upstream_mais_recente);
        match toast("atualizacao", &tr("Atualização do projeto de origem"), &corpo) {
            Ok(()) => shell::set_setting("upstream_atualizacao_avisada", &resultado.upstream_mais_recente),
            Err(e) => log!("atualização do projeto de origem: notificação recusada ({e})"),
        };
    }
    if !resultado.instalavel() {
        return true;
    }
    let novo = resultado.novo;
    if shell::setting("atualizacao_automatica", "0") != "0" {
        if !INSTALANDO.swap(true, Ordering::AcqRel) {
            match updater::instalar(&novo, false) {
                Ok(mut filho) => {
                    log!("atualização automática: instalando {novo} (instalada {})", resultado.atual);
                    if shell::setting("fork_atualizacao_automatica_avisada", "") != novo {
                        registrar();
                        let corpo = format!("WacOS {novo} {}", tr("está sendo instalada automaticamente. O WacOS fecha e abre de novo para aplicar."));
                        if toast("atualizacao", &tr("Atualizações Disponíveis"), &corpo).is_ok() {
                            shell::set_setting("fork_atualizacao_automatica_avisada", &novo);
                            shell::set_setting("fork_atualizacao_avisada", &novo);
                        }
                    }
                    std::thread::spawn(move || {
                        if !matches!(filho.wait(), Ok(status) if status.success()) {
                            log!("atualização automática: instalação de {novo} falhou");
                        }
                        INSTALANDO.store(false, Ordering::Release);
                    });
                }
                Err(e) => {
                    INSTALANDO.store(false, Ordering::Release);
                    log!("atualização automática: não deu para iniciar ({e})");
                }
            }
        }
        return true;
    }
    if !avisar || shell::setting("fork_atualizacao_avisada", "") == novo {
        return true;
    }
    log!("atualização: {novo} disponível (instalada {})", resultado.atual);
    registrar();
    let corpo = format!("WacOS {novo} {}.", tr("está pronto para instalar"));
    match toast("atualizacao", &tr("Atualizações Disponíveis"), &corpo) {
        Ok(()) => shell::set_setting("fork_atualizacao_avisada", &novo),
        Err(e) => log!("atualização: notificação recusada ({e})"),
    };
    true
}
