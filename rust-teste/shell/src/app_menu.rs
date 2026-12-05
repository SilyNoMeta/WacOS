use std::path::{Path, PathBuf};

use comum::acoes_app::{self, AppResolvido};
use comum::ctxmenu::Item;
use comum::windows::core::{Error, Result, HRESULT};
use comum::windows::Win32::Foundation::{ERROR_CANCELLED, E_ACCESSDENIED, HWND};
use comum::windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use comum::windows::Win32::UI::Shell::{
    COPYENGINE_E_RECYCLE_BIN_NOT_FOUND, COPYENGINE_E_RECYCLE_FORCE_NUKE,
    COPYENGINE_E_RECYCLE_PATH_TOO_LONG, COPYENGINE_E_RECYCLE_SIZE_TOO_BIG,
    COPYENGINE_E_USER_CANCELLED,
};
use comum::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use comum::{idioma, tr};

use crate::{alertas, apps, shell};

const TARGET: i32 = 40;
const SHORTCUT: i32 = 41;
const ADMIN: i32 = 42;
const QUIT: i32 = 43;
const UNINSTALL: i32 = 44;

pub struct AppMenu {
    resolved: AppResolvido,
    running: Option<String>,
    folder: Option<PathBuf>,
    admin: Option<AdminLaunch>,
}

pub(crate) enum AdminLaunch {
    Executable {
        path: PathBuf,
        arguments: String,
        folder: PathBuf,
    },
    ShellItem(String),
}

impl AdminLaunch {
    pub(crate) fn executable(path: &Path, arguments: &str, folder: Option<&Path>) -> Option<Self> {
        if !path.is_absolute() || !is_executable(path) {
            return None;
        }
        let folder = folder
            .filter(|path| !path.as_os_str().is_empty())
            .or_else(|| path.parent())?;
        Some(Self::Executable {
            path: path.to_path_buf(),
            arguments: arguments.to_owned(),
            folder: folder.to_path_buf(),
        })
    }

    fn execute(self) {
        match self {
            Self::Executable {
                path,
                arguments,
                folder,
            } => shell::abrir(
                Some("runas"),
                &path.to_string_lossy(),
                &arguments,
                &folder.to_string_lossy(),
                SW_SHOWNORMAL,
            ),
            Self::ShellItem(item) => {
                if let Err(error) = comum::ctxmenu::executar_verbo(HWND::default(), &item, "runas")
                {
                    if error.code() != HRESULT::from_win32(ERROR_CANCELLED.0) {
                        alertas::informar(
                            &tr("Não foi possível executar como administrador."),
                            &error.to_string(),
                            "",
                        );
                    }
                }
            }
        }
    }
}

impl AppMenu {
    pub fn new(parsing: &str) -> Self {
        let mut resolved = resolver(parsing);
        let link = resolved
            .raccourci
            .as_deref()
            .filter(|p| {
                p.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
            })
            .map(acoes_app::ler_lnk);
        let package = package_id(parsing).or_else(|| {
            let link = link.as_ref()?;
            package_id(&link.alvo).or_else(|| package_id(&link.aumid))
        });
        let folder = if let Some((_, family)) = package {
            acoes_app::pasta_do_pacote(family).filter(|path| path.is_absolute())
        } else {
            resolved
                .cible
                .as_deref()
                .filter(|path| !acoes_app::hospedeiro_do_app(path))
                .filter(|path| {
                    link.as_ref()
                        .is_none_or(|link| !indirect_shortcut(path, link))
                })
                .and_then(target_folder)
        };
        let admin = match package {
            Some((id, _)) => shell_admin(id),
            None => desktop_admin(parsing, &resolved, link.as_ref()),
        };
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
        Self {
            resolved,
            running,
            folder,
            admin,
        }
    }

    pub(crate) fn for_game(
        resolved: AppResolvido,
        folder: Option<PathBuf>,
        admin: Option<AdminLaunch>,
    ) -> Self {
        Self {
            resolved,
            running: None,
            folder,
            admin,
        }
    }

    pub(crate) fn with_game_actions(
        mut self,
        folder: Option<PathBuf>,
        admin: Option<AdminLaunch>,
    ) -> Self {
        self.folder = folder;
        self.with_admin_launch(admin)
    }

    pub fn append(&self, items: &mut Vec<Item>, keyboard_reveal: bool) {
        let mut item = Item::new(tr("Mostrar pasta de instalação no Finder"), TARGET)
            .icon(0xE838)
            .disabled(self.folder.is_none());
        if keyboard_reveal && self.folder.is_some() {
            item = item.shortcut("Ctrl+Enter");
        }
        items.push(item);
        if self.resolved.raccourci.is_some() {
            let mut item = Item::new(tr("Mostrar atalho no Finder"), SHORTCUT).icon(0xE8A7);
            if keyboard_reveal && self.folder.is_none() {
                item = item.shortcut("Ctrl+Enter");
            }
            items.push(item);
        }
        let label = if self.admin.is_some() {
            "Executar como administrador"
        } else {
            "Executar como administrador (indisponível)"
        };
        items.push(
            Item::new(tr(label), ADMIN)
                .icon(0xEA18)
                .disabled(self.admin.is_none()),
        );
    }

    pub(crate) fn has_folder(&self) -> bool {
        self.folder.is_some()
    }

    pub(crate) fn reveal_path(&self) -> Option<&Path> {
        self.folder
            .as_deref()
            .or(self.resolved.raccourci.as_deref())
    }

    pub fn append_management(&self, items: &mut Vec<Item>) {
        if self.running.is_some() || self.resolved.desinstalacao.is_some() {
            items.push(Item::sep());
        }
        if self.running.is_some() {
            items.push(Item::new(tr("Encerrar processo…"), QUIT).icon(0xE711));
        }
        self.append_uninstall(items);
    }

    pub(crate) fn append_uninstall(&self, items: &mut Vec<Item>) {
        if self.resolved.desinstalacao.is_some() {
            items.push(Item::new(tr("Desinstalar…"), UNINSTALL).icon(0xE74D));
        }
    }

    pub(crate) fn with_admin_launch(mut self, admin: Option<AdminLaunch>) -> Self {
        self.admin = admin;
        self
    }

    pub fn dispatch(self, command: i32, name: &str, close: impl FnOnce()) {
        match command {
            TARGET | SHORTCUT => {
                if let Some(path) = if command == TARGET {
                    self.folder
                } else {
                    self.resolved.raccourci
                } {
                    close();
                    reveal_path(&path);
                }
            }
            ADMIN => {
                if let Some(admin) = self.admin {
                    close();
                    admin.execute();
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
                    if let Some(exe) = self.resolved.cible {
                        preparar_remocao(name.to_owned(), exe, path, plano);
                    } else {
                        informar_erro(Error::from(E_ACCESSDENIED));
                    }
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

fn preparar_remocao(
    name: String,
    exe: PathBuf,
    path: PathBuf,
    plano: acoes_app::PlanoDesinstalacao,
) {
    std::thread::spawn(move || {
        let excesso = plano.excesso_limite_lixeira();
        shell::na_interface(Box::new(move || match excesso {
            Ok(Some((tamanho, limite))) => confirmar_exclusao_definitiva(
                name,
                exe,
                path,
                MotivoExclusao::Limite { tamanho, limite },
            ),
            Ok(None) => {
                let body = tr("Mover a pasta de “{nome}” para a Lixeira?\n\n{pasta}")
                    .replace("{nome}", &name)
                    .replace("{pasta}", &path.to_string_lossy());
                alertas::confirm(
                    &tr("Mover para a Lixeira"),
                    &body,
                    &tr("Mover para a Lixeira"),
                    Box::new(move || remover_jogo_local(name, exe, path, false)),
                    "",
                );
            }
            Err(error) => informar_erro(error),
        }));
    });
}

enum MotivoExclusao {
    Limite { tamanho: u64, limite: u64 },
    GrandeDemais,
    LixeiraIndisponivel,
}

fn confirmar_exclusao_definitiva(
    name: String,
    exe: PathBuf,
    path: PathBuf,
    motivo: MotivoExclusao,
) {
    let body = texto_exclusao_definitiva(&name, &path, motivo);
    alertas::confirm_cancel_default(
        &tr("Excluir definitivamente?"),
        &body,
        &tr("Excluir definitivamente"),
        Box::new(move || remover_jogo_local(name, exe, path, true)),
        "",
    );
}

fn texto_exclusao_definitiva(name: &str, path: &Path, motivo: MotivoExclusao) -> String {
    let motivo = match motivo {
        MotivoExclusao::Limite { tamanho, limite } => {
            let (mut tamanho_texto, mut limite_texto) =
                (formatar_tamanho(tamanho), formatar_tamanho(limite));
            if tamanho_texto == limite_texto {
                tamanho_texto = format!("{tamanho} {}", tr("bytes"));
                limite_texto = format!("{limite} {}", tr("bytes"));
            }
            tr("A pasta de “{nome}” ({tamanho}) excede o limite da Lixeira ({limite}).")
                .replace("{tamanho}", &tamanho_texto)
                .replace("{limite}", &limite_texto)
        }
        MotivoExclusao::GrandeDemais => {
            tr("A Lixeira recusou a pasta de “{nome}” por causa do tamanho.")
        }
        MotivoExclusao::LixeiraIndisponivel => {
            tr("A Lixeira não pôde receber a pasta de “{nome}”.")
        }
    }
    .replace("{nome}", name);
    let aviso = tr("A exclusão definitiva não pode ser desfeita.");
    format!("{motivo}\n\n{aviso}\n\n{}", path.display())
}

fn formatar_tamanho(bytes: u64) -> String {
    const GIB: u64 = 1024 * 1024 * 1024;
    const MIB: u64 = 1024 * 1024;
    let (escala, unidade) = if bytes >= GIB {
        (GIB, tr("GiB"))
    } else {
        (MIB, tr("MiB"))
    };
    let mut valor = format!("{:.2}", bytes as f64 / escala as f64);
    if idioma::decimal_comma() {
        valor = valor.replace('.', ",");
    }
    format!("{valor} {unidade}")
}

fn remover_jogo_local(name: String, exe: PathBuf, path: PathBuf, definitiva: bool) {
    std::thread::spawn(move || {
        if let Err(error) = executar_remocao(&exe, &path, definitiva) {
            shell::na_interface(Box::new(move || {
                if !definitiva && exige_exclusao_definitiva(error.code()) {
                    let motivo = if error.code() == COPYENGINE_E_RECYCLE_SIZE_TOO_BIG {
                        MotivoExclusao::GrandeDemais
                    } else {
                        MotivoExclusao::LixeiraIndisponivel
                    };
                    confirmar_exclusao_definitiva(name, exe, path, motivo);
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

fn executar_remocao(exe: &Path, root: &Path, definitiva: bool) -> Result<()> {
    let plan = crate::launchpad::game_catalog::plano_jogo_local(exe, true)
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

fn target_folder(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        Some(path.to_path_buf())
    } else {
        path.parent().map(Path::to_path_buf)
    }
}

fn package_id(target: &str) -> Option<(&str, &str)> {
    let id = target.rsplit('\\').next()?;
    if id != target && !target[..target.len() - id.len()].eq_ignore_ascii_case("shell:AppsFolder\\")
    {
        return None;
    }
    let (family, app) = id.split_once('!')?;
    let (name, publisher) = family.rsplit_once('_')?;
    (!name.is_empty()
        && publisher.len() == 13
        && publisher.bytes().all(|c| c.is_ascii_alphanumeric())
        && !app.is_empty())
    .then_some((id, family))
}

fn shell_admin(target: &str) -> Option<AdminLaunch> {
    let parsing = acoes_app::parsing_apps_folder(target)?;
    comum::ctxmenu::tem_verbo(&parsing, "runas").then_some(AdminLaunch::ShellItem(parsing))
}

fn desktop_admin(
    parsing: &str,
    resolved: &AppResolvido,
    link: Option<&acoes_app::AtalhoLnk>,
) -> Option<AdminLaunch> {
    let target = resolved.cible.as_deref()?;
    if let Some(link) = link {
        let path = Path::new(&link.alvo);
        if target != path || indirect_shortcut(path, link) {
            return None;
        }
        return AdminLaunch::executable(path, &link.argumentos, Some(Path::new(&link.pasta)));
    }
    if resolved.raccourci.is_some() || !is_executable(target) {
        return None;
    }
    if target == Path::new(parsing) {
        return AdminLaunch::executable(target, "", None);
    }
    if acoes_app::hospedeiro_do_app(target) {
        return None;
    }
    shell_admin(parsing)
}

fn indirect_shortcut(target: &Path, link: &acoes_app::AtalhoLnk) -> bool {
    acoes_app::hospedeiro_do_app(target)
        || (!link.argumentos.trim().is_empty()
            && (acoes_app::interpretador(target)
                || crate::launchpad::game_catalog::launcher("", &link.alvo)))
}

pub(crate) fn reveal_path(path: &Path) {
    if !acoes_app::abrir_local(path) {
        alertas::informar(
            &tr("Não foi possível abrir o local."),
            &path.to_string_lossy(),
            "",
        );
    }
}

pub fn reveal(parsing: &str) {
    if let Some(path) = AppMenu::new(parsing).reveal_path() {
        reveal_path(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atalho_direto_preserva_argumentos_e_pasta_de_trabalho() {
        let path = std::env::current_exe().unwrap();
        let working_dir = PathBuf::from(r"D:\Apps\Working Directory");
        let arguments = r#"--profile="Project files" --flag"#;
        let resolved = AppResolvido {
            cible: Some(path.clone()),
            ..Default::default()
        };
        let mut link = acoes_app::AtalhoLnk {
            alvo: path.to_string_lossy().into_owned(),
            argumentos: arguments.to_owned(),
            pasta: working_dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let Some(AdminLaunch::Executable {
            path: actual,
            arguments: args,
            folder,
        }) = desktop_admin("Example.lnk", &resolved, Some(&link))
        else {
            panic!("direct shortcut")
        };
        assert_eq!(actual, path);
        assert_eq!(args, arguments);
        assert_eq!(folder, working_dir);
        link.alvo = r"C:\Other\Different.exe".to_owned();
        assert!(desktop_admin("Example.lnk", &resolved, Some(&link)).is_none());
    }

    #[test]
    fn atalhos_indiretos_nao_elevam_o_lancador_compartilhado() {
        let link = acoes_app::AtalhoLnk {
            alvo: r"C:\Steam\Steam.exe".into(),
            argumentos: "-applaunch 42".into(),
            ..Default::default()
        };
        assert!(indirect_shortcut(Path::new(&link.alvo), &link));
        assert!(indirect_shortcut(
            Path::new(r"C:\Windows\explorer.exe"),
            &link
        ));
    }

    #[test]
    fn acoes_indisponiveis_ficam_visiveis_sem_aceitar_comandos() {
        let menu = AppMenu::for_game(AppResolvido::default(), None, None);
        let mut items = Vec::new();
        menu.append(&mut items, false);
        assert!(items.iter().any(|item| item.id == TARGET && item.disabled));
        assert!(items.iter().any(|item| item.id == ADMIN && item.disabled));
        menu.dispatch(ADMIN, "Game", || panic!("disabled command dispatched"));
    }

    #[test]
    fn distingue_ids_de_pacote_de_caminhos_fisicos() {
        let id = "Example.App_8wekyb3d8bbwe!Main";
        assert_eq!(package_id(id), Some((id, "Example.App_8wekyb3d8bbwe")));
        assert_eq!(
            package_id(&format!("shell:AppsFolder\\{id}")).map(|(id, _)| id),
            Some(id)
        );
        assert!(package_id(&format!(r"C:\Apps\{id}.lnk")).is_none());
        assert!(package_id("Contoso_Desktop!Main").is_none());
    }

    #[test]
    fn exclusao_definitiva_so_e_oferecida_quando_a_lixeira_recusa_a_pasta() {
        assert!(exige_exclusao_definitiva(COPYENGINE_E_RECYCLE_SIZE_TOO_BIG));
        assert!(exige_exclusao_definitiva(COPYENGINE_E_RECYCLE_FORCE_NUKE));
        assert!(!exige_exclusao_definitiva(COPYENGINE_E_USER_CANCELLED));
        assert!(!exige_exclusao_definitiva(E_ACCESSDENIED));
    }

    #[test]
    fn exclusao_definitiva_mostra_tamanho_limite_e_caminho() {
        let path = Path::new(r"D:\Games\Example");
        let limite = 1024 * 1024 * 1024;
        let tamanho = limite + 1;
        let aviso =
            texto_exclusao_definitiva("Example", path, MotivoExclusao::Limite { tamanho, limite });
        assert!(aviso.contains(&tamanho.to_string()));
        assert!(aviso.contains(&limite.to_string()));
        assert!(aviso.contains(&tr("A exclusão definitiva não pode ser desfeita.")));
        assert!(aviso.ends_with(path.to_str().unwrap()));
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
            (items, app)
        } else {
            let app = AppMenu::new(&target);
            let mut items = Vec::new();
            app.append_management(&mut items);
            (items, app)
        };
        assert!(items
            .iter()
            .any(|item| item.id == UNINSTALL && !item.disabled));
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
