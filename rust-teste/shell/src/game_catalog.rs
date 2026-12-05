use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use comum::ctxmenu::Item;
use comum::windows::core::*;
use comum::windows::Win32::Storage::FileSystem::{GetLogicalDrives, GetVolumeInformationW};
use comum::windows::Win32::System::Com::*;
use comum::windows::Win32::UI::Shell::*;
use comum::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use comum::*;
use serde::{Deserialize, Serialize};

use crate::{alertas, app_menu::{self, AdminLaunch, AppMenu}, apps, game_library, log, menubar, shell, ui};

const TARGET_PREFIX: &str = "launchpad-game:";
const CATALOG_VERSION: u32 = 1;
pub(crate) type Entries = Arc<Vec<Entry>>;
static CATALOG: LazyLock<Mutex<Option<Catalog>>> = LazyLock::new(|| Mutex::new(load_cached_catalog()));
static UPDATING: Mutex<()> = Mutex::new(());

#[derive(Clone, PartialEq, Eq)]
enum Source {
    Installed(game_library::Game),
    Shortcut(PathBuf),
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    id: String,
    pub name: String,
    source: Source,
    aliases: Vec<(String, String)>,
}

struct Catalog {
    entries: Entries,
    file: CatalogFile,
    persisted: bool,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
struct CatalogFile {
    version: u32,
    roots: Vec<(PathBuf, u32)>,
    indexed: Vec<game_library::Game>,
    installed: Vec<game_library::Game>,
    shortcuts: Vec<(PathBuf, String)>,
}

impl Default for CatalogFile {
    fn default() -> Self {
        Self { version: CATALOG_VERSION, roots: Vec::new(), indexed: Vec::new(), installed: Vec::new(), shortcuts: Vec::new() }
    }
}

fn cache_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Shell").join("game-catalog.json"))
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

fn normalized_roots(roots: &[(PathBuf, u32)]) -> Vec<(String, u32)> {
    let mut keys: Vec<_> = roots.iter().map(|(root, serial)| (path_key(root), *serial)).collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

fn drive_present(path: &Path, mask: u32) -> bool {
    if mask == 0 {
        return true;
    }
    let Some(std::path::Component::Prefix(prefix)) = path.components().next() else { return true };
    match prefix.kind() {
        std::path::Prefix::Disk(drive) | std::path::Prefix::VerbatimDisk(drive) => {
            mask & (1 << (drive.to_ascii_uppercase() - b'A')) != 0
        }
        _ => true,
    }
}

fn read_catalog(path: &Path) -> Option<CatalogFile> {
    let file: CatalogFile = serde_json::from_reader(io::BufReader::new(File::open(path).ok()?)).ok()?;
    (file.version == CATALOG_VERSION).then_some(file)
}

fn load_cached_catalog() -> Option<Catalog> {
    let file = read_catalog(&cache_path()?)?;
    let mask = unsafe { GetLogicalDrives() };
    let active_roots: Vec<_> = file.roots.iter().filter_map(|(root, _)| {
        if !drive_present(root, mask) {
            return None;
        }
        let wide = wz(&root.to_string_lossy());
        let mut serial = 0;
        unsafe { GetVolumeInformationW(pc(&wide), None, Some(&mut serial), None, None, None) }.ok()?;
        Some((root.clone(), serial))
    }).collect();
    let mut visible = file.clone();
    let volumes_changed = remove_unavailable_volumes(&mut visible, &active_roots);
    visible.installed.retain(|game| drive_present(&game.install_dir, mask));
    visible.shortcuts.retain(|(path, _)| drive_present(path, mask));
    Some(Catalog { entries: catalog_entries(&visible), file, persisted: !volumes_changed })
}

fn write_catalog(path: &Path, file: &CatalogFile) -> io::Result<()> {
    fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let result = (|| {
        let mut writer = BufWriter::new(File::create(&temp)?);
        serde_json::to_writer(&mut writer, file)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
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
        self.executable_is_unique(exe).then_some(exe)
    }

    fn executable_is_unique(&self, exe: &Path) -> bool {
        let key = path_key(exe);
        let catalog = CATALOG.lock().unwrap();
        !catalog.as_ref().is_some_and(|catalog| {
            catalog.entries.iter().any(|entry| {
                if entry.id == self.id {
                    return false;
                }
                match &entry.source {
                    Source::Installed(game) => {
                        let same = |path: &Path| path_key(path) == key;
                        game.executable.as_deref().is_some_and(same)
                            || matches!(&game.launch, game_library::Launch::Executable(path) if same(path))
                    }
                    Source::Shortcut(_) => false,
                }
            })
        })
    }

    fn app_menu(&self) -> AppMenu {
        match &self.source {
            Source::Installed(game) => {
                let folder = game.install_dir.is_dir().then(|| game.install_dir.clone());
                let command = game.executable_command().filter(|(exe, _, _)| {
                    self.executable_is_unique(exe) && !launcher("", &exe.to_string_lossy())
                        && !comum::acoes_app::interpretador(exe) && !comum::acoes_app::hospedeiro_do_app(exe)
                });
                let admin = command.and_then(|(exe, args, cwd)| AdminLaunch::executable(exe, args, Some(cwd)));
                if matches!(game.launch, game_library::Launch::Executable(_)) {
                    if let Some((exe, _, _)) = command {
                        return AppMenu::new(&exe.to_string_lossy()).with_game_actions(folder, admin);
                    }
                }
                let uri = match &game.launch {
                    game_library::Launch::Uri(uri) => Some(uri.as_str()),
                    _ => None,
                };
                let resolved = comum::acoes_app::resolver_jogo(uri, None, &game.install_dir);
                AppMenu::for_game(resolved, folder, admin)
            }
            Source::Shortcut(path) => {
                // Catalog shortcuts identify a game through a launcher or protocol.
                let mut resolved = self.id.strip_prefix("steam:").map_or_else(
                    comum::acoes_app::AppResolvido::default,
                    |id| comum::acoes_app::resolver(Path::new(&format!("steam://rungameid/{id}")), None),
                );
                let folder = resolved.cible.as_deref().filter(|p| p.is_dir()).map(Path::to_path_buf);
                resolved.raccourci = path.is_file().then(|| path.clone());
                AppMenu::for_game(resolved, folder, None)
            }
        }
    }

    pub fn menu(&self) -> (Vec<Item>, AppMenu) {
        let path = self.icon_path();
        let app = self.app_menu();
        let mut items = vec![Item::new(tr("Abrir"), 1).icon(0xE8E5)];
        app.append(&mut items, false);
        items.extend([
            Item::sep(),
            Item::new(tr("Ocultar do Launchpad"), 2).icon(0xED1A),
            Item::new(tr("Alterar Ícone…"), 4).icon(0xEB9F),
        ]);
        if apps::has_custom_icon(&self.name, &path) {
            items.push(Item::new(tr("Restaurar Ícone Original"), 5).icon(0xE7A7));
        }
        items.push(Item::new(tr("Renomear…"), 6).icon(0xE8AC));
        if self.direct_executable().is_some() && !apps::list().iter().any(|a| a.pinned && a.exe.eq_ignore_ascii_case(&path)) {
            items.push(Item::new(tr("Manter no Dock"), 7).icon(0xE718));
        }
        app.append_management(&mut items);
        (items, app)
    }

    pub fn context_action(&self, command: i32, app: AppMenu, close: impl FnOnce()) {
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
            _ => app.dispatch(command, &self.name, close),
        }
    }

    pub fn display_name(&self) -> String {
        apps::nome_visivel(&self.name, &self.icon_path())
    }

    pub fn open(&self, reveal: bool) {
        if reveal {
            if let Some(path) = self.app_menu().reveal_path() {
                app_menu::reveal_path(path);
            }
            return;
        }
        let result = match &self.source {
            Source::Installed(game) => game_library::launch(game),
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
    CATALOG.lock().unwrap().as_ref()?.entries.iter().find(|e| e.id == id).cloned()
}

pub(crate) fn plano_jogo_local(exe: &Path, verificar: bool) -> Option<comum::acoes_app::PlanoDesinstalacao> {
    let catalog = CATALOG.lock().unwrap();
    let file = &catalog.as_ref()?.file;
    let key = path_key(exe);
    let mut candidates = file.installed.iter().filter(|game| {
        game.executable.as_deref().is_some_and(|p| path_key(p) == key)
    });
    let game = candidates.next()?;
    let root = &game.install_dir;
    let scope = [path_key(root)];
    if candidates.next().is_some()
        || file.installed.iter().chain(&file.indexed).any(|other| {
            other.id != game.id && (game_in_scopes(other, &scope)
                || in_scopes(root, &[path_key(&other.install_dir)]))
        })
    {
        return None;
    }
    let game = game.clone();
    drop(catalog);
    game_library::raiz_jogo_local(&game, exe, verificar)
        .then(|| comum::acoes_app::plano_jogo_local(&game.install_dir, exe))
        .flatten()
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
    if photo && !std::env::args().any(|arg| arg == "--apps-jeux-reels") {
        return None;
    }
    CATALOG.lock().unwrap().as_ref().map(|catalog| catalog.entries.clone())
}

pub(crate) fn indexed_cache_ready(roots: &[(PathBuf, u32)]) -> bool {
    let roots = normalized_roots(roots);
    CATALOG.lock().unwrap().as_ref().is_some_and(|catalog| {
        catalog.persisted && normalized_roots(&catalog.file.roots) == roots
    })
}

pub(crate) fn indexed_cached_roots() -> Option<Vec<(PathBuf, u32)>> {
    CATALOG.lock().unwrap().as_ref().map(|catalog| catalog.file.roots.clone())
}

pub(crate) fn has_indexed_game_under(path: &Path) -> bool {
    let scopes = [path_key(path)];
    CATALOG.lock().unwrap().as_ref().is_some_and(|catalog| {
        catalog.file.indexed.iter().any(|game| game_in_scopes(game, &scopes))
    })
}

fn in_scopes(path: &Path, scopes: &[String]) -> bool {
    let path = path_key(path);
    scopes.iter().any(|scope| path == *scope || path.strip_prefix(scope).is_some_and(|suffix| suffix.starts_with('\\')))
}

fn game_in_scopes(game: &game_library::Game, scopes: &[String]) -> bool {
    in_scopes(&game.install_dir, scopes)
        || game.executable.as_deref().is_some_and(|exe| in_scopes(exe, scopes))
}

fn remove_unavailable_volumes(file: &mut CatalogFile, connected_roots: &[(PathBuf, u32)]) -> bool {
    let connected = normalized_roots(connected_roots);
    let removed: Vec<_> = normalized_roots(&file.roots).into_iter()
        .filter_map(|root| connected.binary_search(&root).is_err().then_some(root.0))
        .collect();
    if removed.is_empty() {
        return false;
    }
    file.roots.retain(|(root, _)| !in_scopes(root, &removed));
    file.indexed.retain(|game| !game_in_scopes(game, &removed));
    file.installed.retain(|game| !game_in_scopes(game, &removed));
    file.shortcuts.retain(|(path, _)| !in_scopes(path, &removed));
    true
}

fn edition_key(name: &str, path: Option<&Path>) -> Option<(String, String)> {
    let exe = path?.file_name()?;
    Some((name.trim().to_lowercase(), exe.to_string_lossy().to_lowercase()))
}

fn installed_entries(mut games: Vec<game_library::Game>) -> (Vec<Entry>, HashSet<String>) {
    let mut ids = HashSet::new();
    let mut seen = HashSet::new();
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
        if !seen.insert(game.id.clone()) {
            continue;
        }
        ids.insert(game.id.clone());
        if let game_library::Launch::Uri(uri) = &game.launch {
            if let Some(id) = uri_id(uri) {
                ids.insert(id);
            }
        }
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

fn scan_shortcuts() -> Vec<(PathBuf, String)> {
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let mut shortcuts = Vec::new();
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
            if !id.starts_with("steam:") {
                shortcuts.push((path, id));
            }
        });
    }
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    shortcuts.sort_unstable();
    shortcuts.dedup();
    shortcuts
}

fn catalog_entries(file: &CatalogFile) -> Entries {
    let installed_dirs: HashSet<_> = file.installed.iter().map(|g| path_key(&g.install_dir)).collect();
    let indexed = file.indexed.iter().filter(|game| {
        !game.install_dir.ancestors().any(|dir| installed_dirs.contains(&path_key(dir)))
    });
    let games = file.installed.iter().chain(indexed).cloned().collect();
    let (mut entries, mut ids) = installed_entries(games);
    for (path, id) in &file.shortcuts {
        if ids.insert(id.clone()) {
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            entries.push(Entry { id: id.clone(), name, source: Source::Shortcut(path.clone()), aliases: Vec::new() });
        }
    }
    entries.sort_by_cached_key(|e| (e.name.to_lowercase(), e.id.clone()));
    Arc::new(entries)
}

fn current_file() -> Option<CatalogFile> {
    CATALOG.lock().unwrap().as_ref().map(|catalog| catalog.file.clone())
}

fn update_installed(file: &mut CatalogFile) {
    file.installed = game_library::scan_installed();
    file.installed.sort_by_cached_key(|game| (game.id.clone(), path_key(&game.install_dir)));
    file.shortcuts = scan_shortcuts();
}

pub(crate) fn refresh_installed() {
    let _update = UPDATING.lock().unwrap();
    let mut file = current_file().unwrap_or_default();
    update_installed(&mut file);
    publish(file);
}

pub(crate) fn pasta_reciclada(root: &Path) {
    let _update = UPDATING.lock().unwrap();
    let Some(mut file) = current_file() else { return };
    let scopes = [path_key(root)];
    file.installed.retain(|game| !game_in_scopes(game, &scopes));
    file.indexed.retain(|game| !game_in_scopes(game, &scopes));
    publish(file);
}

pub(crate) fn refresh_indexed(paths: Vec<PathBuf>, scopes: Vec<PathBuf>, connected_roots: Vec<(PathBuf, u32)>) {
    update_indexed(paths, scopes, connected_roots, false);
}

pub(crate) fn refresh_all_indexed(paths: Vec<PathBuf>, scopes: Vec<PathBuf>, connected_roots: Vec<(PathBuf, u32)>) {
    update_indexed(paths, scopes, connected_roots, true);
}

fn update_indexed(paths: Vec<PathBuf>, scopes: Vec<PathBuf>, connected_roots: Vec<(PathBuf, u32)>, refresh_stores: bool) {
    let _update = UPDATING.lock().unwrap();
    let previous = current_file();
    let first_scan = previous.is_none();
    let mut file = previous.unwrap_or_default();
    let scopes: Vec<_> = scopes.iter().map(|scope| path_key(scope)).collect();
    let volumes_changed = normalized_roots(&file.roots) != normalized_roots(&connected_roots);
    remove_unavailable_volumes(&mut file, &connected_roots);
    if refresh_stores || first_scan || volumes_changed {
        update_installed(&mut file);
    }
    for (root, serial) in connected_roots {
        let key = path_key(&root);
        if scopes.contains(&key) && !file.roots.iter().any(|(old, _)| path_key(old) == key) {
            file.roots.push((root, serial));
        }
    }
    file.roots.sort_unstable();
    file.indexed.retain(|game| !game_in_scopes(game, &scopes));
    file.indexed.extend(game_library::scan_indexed(paths, &file.installed));
    file.indexed.sort_by_cached_key(|game| (game.id.clone(), path_key(&game.install_dir)));
    file.indexed.dedup();
    publish(file);
}

fn publish(file: CatalogFile) {
    let entries = catalog_entries(&file);
    let (changed, needs_write) = {
        let old = CATALOG.lock().unwrap();
        let changed = old.as_ref().is_none_or(|catalog| catalog.entries != entries);
        let needs_write = old.as_ref().is_none_or(|catalog| !catalog.persisted || catalog.file != file);
        (changed, needs_write)
    };
    if !needs_write {
        return;
    }
    let persisted = cache_path().is_some_and(|path| match write_catalog(&path, &file) {
        Ok(()) => true,
        Err(error) => {
            log!("game_catalog: erro ao gravar catálogo: {error}");
            false
        }
    });
    *CATALOG.lock().unwrap() = Some(Catalog { entries, file, persisted });
    if changed {
        super::rescan();
        crate::spotlight::rescan();
    }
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

    fn example_game(drive: &str) -> game_library::Game {
        let exe = format!("{drive}:/Games/Example/Example.exe");
        serde_json::from_value(serde_json::json!({
            "id": format!("local:{drive}"),
            "name": "Example",
            "store": "Local",
            "install_dir": format!("{drive}:/Games/Example"),
            "launch": { "Executable": exe },
            "executable": exe,
        })).unwrap()
    }

    #[test]
    fn snapshot_replaces_the_previous_version_and_rejects_bad_data() {
        let dir = std::env::temp_dir().join(format!(
            "wacos-game-catalog-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let path = dir.join("catalog.json");
        let mut file = CatalogFile::default();
        write_catalog(&path, &file).unwrap();
        file.shortcuts.push((PathBuf::from("C:/Desktop/Game.url"), "uplay://launch/1".into()));
        file.indexed.push(example_game("D"));
        write_catalog(&path, &file).unwrap();
        let reloaded = read_catalog(&path).unwrap();
        let entries = catalog_entries(&reloaded);
        assert_eq!(entries[0].target(), "launchpad-game:local:D");
        assert_eq!(entries[0].icon_path(), "D:/Games/Example/Example.exe");
        assert_eq!(entries[1].target(), "launchpad-game:uplay://launch/1");

        file.version += 1;
        write_catalog(&path, &file).unwrap();
        assert!(read_catalog(&path).is_none());
        fs::write(&path, "{").unwrap();
        assert!(read_catalog(&path).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cache_drops_removed_and_replaced_volumes_and_preserves_others() {
        let mut file = CatalogFile {
            roots: vec![(PathBuf::from("C:\\"), 1), (PathBuf::from("D:\\"), 2), (PathBuf::from("E:\\"), 3)],
            indexed: ["C", "D", "E"].into_iter().map(example_game).collect(),
            shortcuts: vec![
                (PathBuf::from("c:/Desktop/Keep.url"), "keep".into()),
                (PathBuf::from("d:/Desktop/Remove.url"), "remove".into()),
                (PathBuf::from("e:/Desktop/Replace.url"), "replace".into()),
            ],
            ..CatalogFile::default()
        };
        assert!(remove_unavailable_volumes(&mut file, &[(PathBuf::from("c:/"), 1), (PathBuf::from("e:/"), 4)]));
        assert_eq!(file.roots, [(PathBuf::from("C:\\"), 1)]);
        assert_eq!(file.indexed.len(), 1);
        assert_eq!(file.indexed[0].id, "local:C");
        assert_eq!(file.shortcuts.len(), 1);
        assert_eq!(file.shortcuts[0].1, "keep");
        assert!(in_scopes(Path::new("C:/Games/Game/game.exe"), &["c:\\games\\game".into()]));
        assert!(!in_scopes(Path::new("C:/Games/Game Tools/tool.exe"), &["c:\\games\\game".into()]));
    }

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
