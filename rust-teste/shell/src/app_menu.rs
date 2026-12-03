use std::path::Path;

use comum::acoes_app::{self, AppResolvido};
use comum::ctxmenu::Item;
use comum::tr;
use comum::windows::Win32::Foundation::HWND;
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
        let resolved = resolver(parsing);
        let executable = resolved.cible.as_deref().filter(|path| is_executable(path));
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
                    let name = name.to_owned();
                    let body = tr("Desinstalar “{nome}”?").replace("{nome}", &name);
                    alertas::confirm(
                        &tr("Desinstalar…"),
                        &body,
                        &tr("Desinstalar"),
                        Box::new(move || {
                            if let Err(error) = plano.executar(HWND::default()) {
                                alertas::informar(
                                    &tr("Não foi possível desinstalar o aplicativo."),
                                    &error.to_string(),
                                    "",
                                );
                            }
                        }),
                        "",
                    );
                }
            }
            _ => {}
        }
    }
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
