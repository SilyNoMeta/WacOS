use std::path::{Path, PathBuf};

use comum::acoes_app::{self, AppResolvido};
use comum::ctxmenu::Item;
use comum::tr;
use comum::windows::core::{Error, Result, HRESULT};
use comum::windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_CANCELLED, HWND};
use comum::windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use comum::windows::Win32::UI::Shell::{
    COPYENGINE_E_RECYCLE_BIN_NOT_FOUND, COPYENGINE_E_RECYCLE_FORCE_NUKE,
    COPYENGINE_E_RECYCLE_PATH_TOO_LONG, COPYENGINE_E_RECYCLE_SIZE_TOO_BIG,
    COPYENGINE_E_USER_CANCELLED,
};
use comum::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::{alertas, apps, shell};

const TARGET: i32 = 40;
const SHORTCUT: i32 = 41;
const ADMIN: i32 = 42;
const QUIT: i32 = 43;
const UNINSTALL: i32 = 44;

pub struct AppMenu {
    resolved: AppResolvido,
    running: Option<String>,
}

impl AppMenu {
    pub fn new(parsing: &str) -> Self {
        let mut resolved = resolver(parsing);
        let executable = resolved.cible.as_deref().filter(|path| is_executable(path));
        if resolved.desinstalacao.is_none() {
            resolved.desinstalacao = executable.and_then(|exe| {
                crate::launchpad::game_catalog::plano_jogo_local(exe, false)
                    .or_else(|| acoes_app::plano_desinstalador_local(exe.parent()?, exe))
            });
        }
        let aumid = format!("aumid:{}", parsing.to_lowercase());
        let running = apps::list()
            .iter()
            .find(|app| {
                !app.wins.is_empty()
                    && (app.id == aumid
                        || executable.is_some_and(|path| {
                            app.exe.eq_ignore_ascii_case(&path.to_string_lossy())
                        }))
            })
            .map(|app| app.id.clone());
        Self { resolved, running }
    }

    pub fn so_desinstalacao(mut resolved: AppResolvido) -> Option<Self> {
        resolved.desinstalacao.as_ref()?;
        resolved.raccourci = None;
        resolved.cible = None;
        Some(Self { resolved, running: None })
    }

    pub fn append(&self, items: &mut Vec<Item>, keyboard_reveal: bool) {
        if let Some(target) = &self.resolved.cible {
            let label = if target.is_dir() {
                "Mostrar pasta de instalação no Finder"
            } else {
                "Mostrar destino no Finder"
            };
            let mut item = Item::new(tr(label), TARGET).icon(0xE838);
            if keyboard_reveal {
                item = item.shortcut("Ctrl+Enter");
            }
            items.push(item);
        }
        if self.resolved.raccourci.is_some() {
            let mut item = Item::new(tr("Mostrar atalho no Finder"), SHORTCUT).icon(0xE8A7);
            if keyboard_reveal && self.resolved.cible.is_none() {
                item = item.shortcut("Ctrl+Enter");
            }
            items.push(item);
        }
        if self.executable().is_some() {
            items.push(Item::new(tr("Executar como administrador"), ADMIN).icon(0xEA18));
        }
    }

    pub fn append_management(&self, items: &mut Vec<Item>) {
        if self.running.is_some() || self.resolved.desinstalacao.is_some() {
            items.push(Item::sep());
        }
        if self.running.is_some() {
            items.push(Item::new(tr("Encerrar processo…"), QUIT).icon(0xE711));
        }
        if self.resolved.desinstalacao.is_some() {
            items.push(Item::new(tr("Desinstalar…"), UNINSTALL).icon(0xE74D));
        }
    }

    fn executable(&self) -> Option<&Path> {
        self.resolved
            .cible
            .as_deref()
            .filter(|path| is_executable(path))
    }

    pub fn dispatch(self, command: i32, name: &str, close: impl FnOnce()) {
        match command {
            TARGET | SHORTCUT => {
                if let Some(path) = if command == TARGET {
                    self.resolved.cible
                } else {
                    self.resolved.raccourci
                } {
                    close();
                    if !acoes_app::abrir_local(&path) {
                        alertas::informar(
                            &tr("Não foi possível abrir o local."),
                            &path.to_string_lossy(),
                            "",
                        );
                    }
                }
            }
            ADMIN => {
                if let Some(exe) = self.executable() {
                    close();
                    let link = self.resolved.raccourci.as_deref().filter(|path| {
                        path.is_file()
                            && path
                                .extension()
                                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                    });
                    let pasta = if link.is_none() {
                        exe.parent()
                            .map(|dir| dir.to_string_lossy())
                            .unwrap_or_default()
                    } else {
                        Default::default()
                    };
                    shell::abrir(
                        Some("runas"),
                        &link.unwrap_or(exe).to_string_lossy(),
                        "",
                        &pasta,
                        SW_SHOWNORMAL,
                    );
                }
            }
            QUIT => {
                if let Some(id) = self.running {
                    close();
                    let body = tr("Encerrar “{nome}”? O trabalho não salvo pode ser perdido.")
                        .replace("{nome}", name);
                    alertas::confirm(
                        &tr("Encerrar processo?"),
                        &body,
                        &tr("Encerrar agora"),
                        Box::new(move || {
                            if let Some(app) = apps::find_by_id(&id) {
                                apps::quit(app);
                            }
                        }),
                        "",
                    );
                }
            }
            UNINSTALL => {
                if let Some(plano) = self.resolved.desinstalacao {
                    close();
                    let Some(path) = plano.pasta_para_reciclar().map(Path::to_path_buf) else {
                        if let Err(error) = plano.executar(HWND::default()) {
                            informar_erro(error);
                        }
                        return;
                    };
                    let body = tr("Mover a pasta de “{nome}” para a Lixeira?\n\n{pasta}")
                        .replace("{nome}", name)
                        .replace("{pasta}", &path.to_string_lossy());
                    let exe = self.resolved.cible;
                    let name = name.to_owned();
                    alertas::confirm(
                        &tr("Desinstalar…"),
                        &body,
                        &tr("Excluir"),
                        Box::new(move || remover_jogo_local(name, exe, path, false)),
                        "",
                    );
                }
            }
            _ => {}
        }
    }
}

fn informar_erro(error: Error) {
    if error.code() == COPYENGINE_E_USER_CANCELLED
        || error.code() == HRESULT::from_win32(ERROR_CANCELLED.0)
    {
        return;
    }
    alertas::informar(
        &tr("Não foi possível desinstalar o aplicativo."),
        &error.to_string(),
        "",
    );
}

fn remover_jogo_local(name: String, exe: Option<PathBuf>, path: PathBuf, definitiva: bool) {
    std::thread::spawn(move || {
        if let Err(error) = executar_remocao(exe.as_deref(), &path, definitiva) {
            shell::na_interface(Box::new(move || {
                if !definitiva && exige_exclusao_definitiva(error.code()) {
                    let mensagem = if error.code() == COPYENGINE_E_RECYCLE_SIZE_TOO_BIG {
                        "Esta pasta excede a capacidade da Lixeira. Excluir definitivamente?\n\n{pasta}"
                    } else {
                        "Não é possível mover a pasta de “{nome}” para a Lixeira. Excluir definitivamente?\n\n{pasta}"
                    };
                    let body = tr(mensagem)
                        .replace("{nome}", &name)
                        .replace("{pasta}", &path.to_string_lossy());
                    alertas::confirm(
                        &tr("Desinstalar…"),
                        &body,
                        &tr("Excluir"),
                        Box::new(move || remover_jogo_local(name, exe, path, true)),
                        "",
                    );
                } else {
                    informar_erro(error);
                }
            }));
        }
    });
}

fn exige_exclusao_definitiva(code: HRESULT) -> bool {
    matches!(
        code,
        COPYENGINE_E_RECYCLE_SIZE_TOO_BIG
            | COPYENGINE_E_RECYCLE_FORCE_NUKE
            | COPYENGINE_E_RECYCLE_PATH_TOO_LONG
            | COPYENGINE_E_RECYCLE_BIN_NOT_FOUND
    )
}

fn executar_remocao(exe: Option<&Path>, root: &Path, definitiva: bool) -> Result<()> {
    let plan = exe
        .and_then(|exe| crate::launchpad::game_catalog::plano_jogo_local(exe, true))
        .filter(|plan| plan.pasta_para_reciclar() == Some(root))
        .ok_or_else(|| Error::from(E_ACCESSDENIED))?;
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let result = if definitiva {
        plan.excluir_pasta_definitivamente(HWND::default())
    } else {
        plan.executar(HWND::default())
    };
    unsafe { CoUninitialize() };
    result?;
    crate::launchpad::game_catalog::pasta_reciclada(root);
    Ok(())
}

fn is_executable(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
}

fn resolver(parsing: &str) -> AppResolvido {
    let path = Path::new(parsing);
    let id = (!path.is_absolute()).then_some(parsing);
    acoes_app::resolver(path, id)
}

pub fn reveal(parsing: &str) {
    let resolved = resolver(parsing);
    if let Some(path) = resolved.cible.or(resolved.raccourci) {
        if !acoes_app::abrir_local(&path) {
            alertas::informar(
                &tr("Não foi possível abrir o local."),
                &path.to_string_lossy(),
                "",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusao_definitiva_so_e_oferecida_quando_a_lixeira_recusa_a_pasta() {
        assert!(exige_exclusao_definitiva(COPYENGINE_E_RECYCLE_SIZE_TOO_BIG));
        assert!(exige_exclusao_definitiva(COPYENGINE_E_RECYCLE_FORCE_NUKE));
        assert!(!exige_exclusao_definitiva(COPYENGINE_E_USER_CANCELLED));
        assert!(!exige_exclusao_definitiva(E_ACCESSDENIED));
    }

    #[test]
    #[ignore = "verificação de leitura no catálogo local desta sessão Windows"]
    fn jogo_local_real_no_menu() {
        let exe = std::env::var("WACOS_TEST_LOCAL_GAME_EXE").unwrap();
        let root = std::env::var("WACOS_TEST_LOCAL_GAME_ROOT").unwrap();
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let target = std::env::var("WACOS_TEST_LOCAL_GAME_TARGET").unwrap_or(exe.clone());
        let (items, app) = if let Some(game) = crate::launchpad::game_catalog::find(&target) {
            let (items, app) = game.menu();
            (items, app.unwrap())
        } else {
            let app = AppMenu::new(&target);
            let mut items = Vec::new();
            app.append_management(&mut items);
            (items, app)
        };
        assert!(items.iter().any(|item| item.id == UNINSTALL && !item.disabled));
        assert_eq!(
            app.resolved.desinstalacao.unwrap().pasta_para_reciclar(),
            Some(Path::new(&root))
        );
        assert_eq!(
            crate::launchpad::game_catalog::plano_jogo_local(Path::new(&exe), true)
                .unwrap()
                .pasta_para_reciclar(),
            Some(Path::new(&root))
        );
        unsafe { CoUninitialize() };
    }
}
