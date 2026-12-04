use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use comum::ctxmenu::Item;
use comum::windows::core::*;
use comum::windows::Win32::System::Com::*;
use comum::windows::Win32::UI::Shell::*;
use comum::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use comum::*;

use crate::{alertas, apps, game_library, menubar, shell, ui};

const TARGET_PREFIX: &str = "launchpad-game:";
pub(crate) type Entries = Arc<Vec<Entry>>;
static CATALOG: Mutex<Option<(Instant, Entries)>> = Mutex::new(None);
static SCANNING: Mutex<()> = Mutex::new(());
static REFRESHING: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
enum Source {
    Installed(game_library::Game),
    Shortcut(PathBuf),
}

#[derive(Clone)]
pub(crate) struct Entry {
    id: String,
    pub name: String,
    source: Source,
    aliases: Vec<(String, String)>,
}

impl Entry {
    pub fn target(&self) -> String {
        format!("{TARGET_PREFIX}{}", self.id)
    }

    fn icon_path(&self) -> String {
        match &self.source {
            Source::Installed(game) => game.executable.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            Source::Shortcut(path) => path.to_string_lossy().into_owned(),
        }
    }

    pub fn icon(&self, size: i32) -> Option<ui::Img> {
        let path = self.icon_path();
        let custom = apps::custom_icon(&self.name, &path);
        if !custom.is_empty() {
            if let Some(icon) = ui::load_png(&custom) {
                return Some(icon);
            }
        }
        let icon = if path.is_empty() { None } else {
            ui::shell_image(&path, size, true).or_else(|| ui::shell_image(&path, size, false))
        };
        icon.or_else(|| {
            if let Source::Installed(game) = &self.source {
                game.art.as_ref().and_then(|path| ui::load_png(&path.to_string_lossy()))
            } else {
                None
            }
        })
    }

    fn direct_executable(&self) -> Option<&Path> {
        let Source::Installed(game) = &self.source else { return None };
        let exe = game.direct_executable()?;
        let path = exe.to_string_lossy();
        let shared = CATALOG.lock().unwrap().as_ref().is_some_and(|(_, entries)| {
            entries.iter().any(|entry| entry.id != self.id && entry.icon_path().eq_ignore_ascii_case(&path))
        });
        (!shared).then_some(exe)
    }

    fn app_menu(&self) -> Option<crate::app_menu::AppMenu> {
        self.direct_executable().map(|exe| crate::app_menu::AppMenu::new(&exe.to_string_lossy()))
    }

    pub fn menu(&self) -> (Vec<Item>, Option<crate::app_menu::AppMenu>) {
        let path = self.icon_path();
        let app = self.app_menu();
        let mut items = vec![
            Item::new(tr("Abrir"), 1).icon(0xE8E5),
            Item::new(tr("Mostrar no Finder"), 3).icon(0xE838),
            Item::sep(),
            Item::new(tr("Ocultar do Launchpad"), 2).icon(0xED1A),
            Item::new(tr("Alterar Ícone…"), 4).icon(0xEB9F),
        ];
        if apps::has_custom_icon(&self.name, &path) {
            items.push(Item::new(tr("Restaurar Ícone Original"), 5).icon(0xE7A7));
        }
        items.push(Item::new(tr("Renomear…"), 6).icon(0xE8AC));
        if let Some(app) = &app {
            if !apps::list().iter().any(|a| a.pinned && a.exe.eq_ignore_ascii_case(&path)) {
                items.push(Item::new(tr("Manter no Dock"), 7).icon(0xE718));
            }
            app.append(&mut items, false);
            app.append_management(&mut items);
        }
        (items, app)
    }

    pub fn context_action(&self, command: i32, app: Option<crate::app_menu::AppMenu>, close: impl FnOnce()) {
        let path = self.icon_path();
        match command {
            4 => {
                close();
                apps::choose_icon(&self.name, &path);
            }
            5 => apps::restore_icon(&self.name, &path),
            6 => {
                close();
                apps::renomear(&self.name, &path);
            }
            7 => {
                if self.direct_executable().is_some_and(|exe| apps::pin_path(&exe.to_string_lossy(), -1)) {
                    crate::dock::update();
                }
            }
            _ => {
                if let Some(app) = app {
                    app.dispatch(command, &self.name, close);
                }
            }
        }
    }

    pub fn display_name(&self) -> String {
        apps::nome_visivel(&self.name, &self.icon_path())
    }

    pub fn open(&self, reveal: bool) {
        let result = match &self.source {
            Source::Installed(game) if reveal => game_library::open_folder(game),
            Source::Installed(game) => game_library::launch(game),
            Source::Shortcut(path) if reveal => {
                if comum::acoes_app::abrir_local(path) { Ok(()) } else { Err(tr("Não foi possível abrir o local.")) }
            }
            Source::Shortcut(path) => {
                shell::abrir(Some("open"), &path.to_string_lossy(), "", "", SW_SHOWNORMAL);
                Ok(())
            }
        };
        if let Err(message) = result {
            alertas::informar(&self.name, &message, "");
        }
    }
}

pub(crate) fn game_target(target: &str) -> bool {
    target.starts_with(TARGET_PREFIX)
}

pub(crate) fn find(target: &str) -> Option<Entry> {
    let id = target.strip_prefix(TARGET_PREFIX)?;
    CATALOG.lock().unwrap().as_ref()?.1.iter().find(|e| e.id == id).cloned()
}

fn steam_id(id: &str) -> Option<String> {
    let n: u32 = id.parse().ok()?;
    (n != 0).then(|| format!("steam:{n}"))
}

fn uri_id(uri: &str) -> Option<String> {
    let uri = uri.trim().to_ascii_lowercase();
    if let Some(id) = uri.strip_prefix("steam://rungameid/").or_else(|| uri.strip_prefix("steam://run/")) {
        return steam_id(id.split('/').next().unwrap_or(""));
    }
    let (path, query) = uri.split_once('?').unwrap_or((&uri, ""));
    let is_game = (path.starts_with("com.epicgames.launcher://apps/") && query.split('&').any(|p| p == "action=launch"))
        || path.starts_with("uplay://launch/") || path.starts_with("origin://launchgame/")
        || path.starts_with("goggalaxy://launch/");
    is_game.then(|| path.trim_end_matches('/').to_owned())
}

fn shortcut_id(path: &Path) -> Option<String> {
    let extension = path.extension()?.to_str()?;
    if extension.eq_ignore_ascii_case("url") {
        let mut bytes = Vec::new();
        std::fs::File::open(path).ok()?.take(16_384).read_to_end(&mut bytes).ok()?;
        let text = if let Some(bytes) = bytes.strip_prefix(&[0xFF, 0xFE]) {
            String::from_utf16_lossy(&bytes.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect::<Vec<_>>())
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };
        return text.lines().find_map(|line| {
            let (key, value) = line.trim().split_once('=')?;
            key.eq_ignore_ascii_case("URL").then(|| uri_id(value)).flatten()
        });
    }
    if !extension.eq_ignore_ascii_case("lnk") {
        return None;
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist = link.cast::<IPersistFile>().ok()?;
        let file = wz(&path.to_string_lossy());
        persist.Load(pc(&file), STGM_READ).ok()?;
        let mut target = [0u16; 512];
        let mut arguments = [0u16; 2048];
        let _ = link.GetPath(&mut target, std::ptr::null_mut(), 0);
        let _ = link.GetArguments(&mut arguments);
        let target = from_w(&target).to_ascii_lowercase();
        let arguments = from_w(&arguments);
        if target.ends_with("\\steam.exe") {
            if let Some(id) = arguments.trim().strip_prefix("-applaunch ").and_then(|s| s.split_whitespace().next()) {
                return steam_id(id.trim_matches('"'));
            }
        }
        uri_id(&target).or_else(|| {
            if launcher("", &target) || target.ends_with("\\explorer.exe") {
                arguments.split_whitespace().find_map(|a| uri_id(a.trim_matches('"')))
            } else {
                None
            }
        })
    }
}

fn collect_shortcuts(dir: &Path, depth: u8, add: &mut impl FnMut(PathBuf, String)) {
    if !dir.is_dir() {
        return;
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if depth > 0 && kind.is_dir() {
                collect_shortcuts(&path, depth - 1, add);
            } else if kind.is_file() {
                if let Some(id) = shortcut_id(&path) {
                    add(path, id);
                }
            }
        }
    }
}

pub(crate) fn for_loader(photo: bool) -> Option<Entries> {
    if photo {
        return std::env::args().any(|arg| arg == "--apps-jeux-reels").then(scan);
    }
    let (fresh, entries) = CATALOG.lock().unwrap().as_ref()
        .map_or((false, None), |(at, entries)| (at.elapsed() < Duration::from_secs(60), Some(entries.clone())));
    if !fresh && !REFRESHING.swap(true, Ordering::AcqRel) {
        if std::thread::Builder::new().name("launchpad-games".into()).spawn(|| {
            let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            scan();
            if com.is_ok() {
                unsafe { CoUninitialize() };
            }
            REFRESHING.store(false, Ordering::Release);
            super::rescan();
            crate::spotlight::rescan();
        }).is_err() {
            REFRESHING.store(false, Ordering::Release);
        }
    }
    entries
}

fn edition_key(name: &str, path: Option<&Path>) -> Option<(String, String)> {
    let exe = path?.file_name()?;
    Some((name.trim().to_lowercase(), exe.to_string_lossy().to_lowercase()))
}

fn installed_entries(mut games: Vec<game_library::Game>) -> (Vec<Entry>, HashSet<String>) {
    let mut ids = HashSet::new();
    games.sort_by_cached_key(|game| {
        let priority = match game.launch {
            game_library::Launch::Uri(_) => 0,
            game_library::Launch::Executable(_) => 1,
            game_library::Launch::Unavailable => 2,
        };
        (priority, game.install_dir.to_string_lossy().to_lowercase(), game.id.clone())
    });
    let mut editions = HashMap::<(String, String), usize>::new();
    let mut entries: Vec<Entry> = Vec::new();
    for game in games {
        if let game_library::Launch::Uri(uri) = &game.launch {
            if let Some(id) = uri_id(uri) {
                ids.insert(id);
            }
        }
        ids.insert(game.id.clone());
        if let Some((key, path)) = game.executable.as_deref().and_then(|path| Some((edition_key(&game.name, Some(path))?, path))) {
            if let Some(&index) = editions.get(&key) {
                entries[index].aliases.push((game.id, path.to_string_lossy().into_owned()));
                continue;
            }
            editions.insert(key, entries.len());
        }
        entries.push(Entry { id: game.id.clone(), name: game.name.clone(), source: Source::Installed(game), aliases: Vec::new() });
    }
    (entries, ids)
}

fn scan() -> Entries {
    let _scan = SCANNING.lock().unwrap();
    if let Some(entries) = CATALOG.lock().unwrap().as_ref().filter(|(at, _)| at.elapsed() < Duration::from_secs(60)).map(|(_, e)| e.clone()) {
        return entries;
    }
    let (mut entries, mut ids) = installed_entries(game_library::scan_installed());
    for (folder, depth) in [
        (FOLDERID_Programs, 4), (FOLDERID_CommonPrograms, 4), (FOLDERID_Desktop, 0), (FOLDERID_PublicDesktop, 0),
    ] {
        let dir = menubar::known_folder(&folder);
        if dir.is_empty() {
            continue;
        }
        collect_shortcuts(Path::new(&dir), depth, &mut |path, id| {
            // O catálogo da Steam é quem confirma a instalação e distingue
            // jogos de ferramentas e atalhos antigos de produtos removidos.
            if id.starts_with("steam:") || !ids.insert(id.clone()) {
                return;
            }
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            entries.push(Entry { id, name, source: Source::Shortcut(path), aliases: Vec::new() });
        });
    }
    entries.sort_by_cached_key(|e| e.name.to_lowercase());
    let entries = Arc::new(entries);
    *CATALOG.lock().unwrap() = Some((Instant::now(), entries.clone()));
    entries
}

fn folded(name: &str) -> String {
    name.chars().filter(|ch| ch.is_ascii_alphanumeric()).map(|ch| ch.to_ascii_lowercase()).collect()
}

pub(crate) fn old_games_app(name: &str, parsing: &str) -> bool {
    let target = parsing.to_ascii_lowercase();
    target.ends_with("wacosgames.exe") || target.ends_with("wacosgames.lnk")
        || matches!(folded(name).as_str(), "wacosgames" | "wacosjogos")
}

pub(crate) fn native_game(parsing: &str) -> bool {
    let target = parsing.to_ascii_lowercase();
    uri_id(&target).is_some_and(|id| !id.starts_with("steam:"))
        || ["microsoft.minecraftuwp_", "microsoft.minecraftwindowsbeta_", "microsoft.microsoftsolitairecollection_", "robloxcorporation.roblox_"]
            .iter().any(|id| target.starts_with(id))
}

pub(crate) fn launcher(name: &str, parsing: &str) -> bool {
    let target = parsing.rsplit(['\\', '/']).next().unwrap_or(parsing).to_ascii_lowercase();
    if target.starts_with("microsoft.gamingapp_") || target == "com.hoyoverse.hyp" {
        return true;
    }
    if name.is_empty() && matches!(target.as_str(),
        "steam.exe" | "epicgameslauncher.exe" | "galaxyclient.exe" | "battle.net.exe" |
        "ubisoftconnect.exe" | "upc.exe" | "eadesktop.exe" | "origin.exe" | "riotclientservices.exe" |
        "hoyoplay.exe" | "playnite.desktopapp.exe" | "lutris.exe" | "minecraftlauncher.exe" | "modrinth app.exe")
    {
        return true;
    }
    matches!(folded(name).as_str(),
        "steam" | "epicgames" | "epicgameslauncher" | "goggalaxy" | "goggalaxy20" | "battlenet" |
        "ubisoftconnect" | "uplay" | "eaapp" | "origin" | "riotclient" | "hoyoplay" | "hoyoplaylauncher" | "hoyoverselauncher" |
        "xbox" | "xboxapp" | "playnite" | "rockstargameslauncher" | "amazongames" | "minecraftlauncher" | "modrinthapp")
}

/// Entradas do AppsFolder às vezes são o mesmo atalho de instalação. A identidade
/// explícita do jogo vence. Quando há apenas um caminho, exige também o nome.
pub(crate) fn duplicates(entries: &[Entry]) -> impl Fn(&str, &str) -> bool + '_ {
    let mut by_id = HashSet::new();
    let mut by_name: HashMap<String, Vec<&Entry>> = HashMap::new();
    for entry in entries {
        by_id.insert(entry.id.as_str());
        by_id.extend(entry.aliases.iter().map(|(id, _)| id.as_str()));
        by_name.entry(folded(&entry.name)).or_default().push(entry);
    }
    move |name, parsing| {
        let lower = parsing.to_ascii_lowercase();
        let id = lower.strip_prefix("steam.app.").and_then(steam_id).or_else(|| uri_id(&lower));
        if id.as_deref().is_some_and(|id| by_id.contains(id)) {
            return true;
        }
        by_name.get(&folded(name)).is_some_and(|same| same.iter().any(|entry| {
            let path = entry.icon_path();
            let matches = |p: &str| path.eq_ignore_ascii_case(p) || entry.aliases.iter().any(|(_, alias)| alias.eq_ignore_ascii_case(p));
            if !parsing.is_empty() && matches(parsing) {
                return true;
            }
            if path.is_empty() || Path::new(parsing).is_absolute() {
                return false;
            }
            let resolved = comum::acoes_app::resolver(Path::new(parsing), Some(parsing));
            resolved.cible.or(resolved.raccourci).is_some_and(|p| matches(&p.to_string_lossy()))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_playable_shortcuts_pass_and_steam_matches_installed_identity() {
        assert_eq!(uri_id("steam://rungameid/570").as_deref(), Some("steam:570"));
        assert_ne!(uri_id("steam://rungameid/570"), uri_id("steam://rungameid/730"));
        assert!(uri_id("steam://open/library").is_none());
        assert!(uri_id("com.epicgames.launcher://apps/id?action=launch&silent=true").is_some());
        assert!(uri_id("com.epicgames.launcher://store").is_none());
    }

    #[test]
    fn edition_identity_uses_both_the_title_and_executable_name() {
        let c = Path::new("C:/Games/Enhanced/GTA5_Enhanced.exe");
        let e = Path::new("E:/Rockstar/Enhanced/GTA5_ENHANCED.exe");
        assert_eq!(edition_key("GTA V Enhanced", Some(c)), edition_key("GTA V Enhanced", Some(e)));
        assert_ne!(edition_key("GTA V Enhanced", Some(c)), edition_key("GTA V Legacy", Some(c)));
        assert_ne!(edition_key("GTA V Enhanced", Some(c)), edition_key("GTA V Enhanced", Some(Path::new("E:/Games/GTA5.exe"))));
        assert!(!launcher("Steam FPS Monitor", "steam.exe"));
        assert!(launcher("GOG GALAXY", "GalaxyClient.exe"));
    }
}
