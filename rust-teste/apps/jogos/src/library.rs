use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use comum::windows::core::{PCWSTR, PWSTR};
use comum::windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS, HWND};
use comum::windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use comum::windows::Win32::System::Registry::*;
use comum::windows::Win32::UI::Shell::ShellExecuteW;
use comum::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Store { Steam, Epic, Gog, Ubisoft, Xbox, Ea, Local }

impl Store {
    pub fn label(self) -> &'static str {
        match self {
            Self::Steam => "Steam", Self::Epic => "Epic Games", Self::Gog => "GOG",
            Self::Ubisoft => "Ubisoft Connect", Self::Xbox => "Xbox", Self::Ea => "EA app",
            Self::Local => "Local",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Steam => "steam", Self::Epic => "epic", Self::Gog => "gog", Self::Ubisoft => "ubisoft",
            Self::Xbox => "xbox", Self::Ea => "ea", Self::Local => "local",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Launch { Uri(String), Executable(PathBuf), Unavailable }

#[derive(Clone, Debug)]
pub struct Game {
    pub id: String,
    pub name: String,
    pub store: Store,
    pub install_dir: PathBuf,
    pub launch: Launch,
    pub executable: Option<PathBuf>,
    pub art: Option<PathBuf>,
    pub hero: Option<PathBuf>,
    pub description: Option<String>,
    pub steam_appid: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Preferences {
    pub favorites: HashSet<String>,
    pub manual_folders: Vec<PathBuf>,
    pub recently_played: Vec<String>,
}

impl Preferences {
    pub fn record_launch(&mut self, id: &str) {
        self.recently_played.retain(|entry| entry != id);
        self.recently_played.insert(0, id.to_owned());
        self.recently_played.truncate(50);
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Metadata {
    pub art: Option<PathBuf>,
    pub hero: Option<PathBuf>,
    pub description: Option<String>,
    pub developers: Vec<String>,
    pub genres: Vec<String>,
    pub release_date: Option<String>,
    pub store_url: Option<String>,
}

pub fn load_preferences() -> Preferences {
    json_file(&comum::data_path("games.json")).unwrap_or_default()
}

pub fn save_preferences(preferences: &Preferences) -> io::Result<()> {
    let data = serde_json::to_vec_pretty(preferences).map_err(io::Error::other)?;
    atomic_write(&comum::data_path("games.json"), &data)
}

fn atomic_write(path: &Path, data: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
    let temporary = path.with_extension(format!("{}.{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let result = (|| {
        let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&temporary)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    if result.is_err() { let _ = fs::remove_file(temporary); }
    result
}

const FILE_LIMIT: u64 = 4 * 1024 * 1024;
fn read_limited(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path).ok()?.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

fn json_file<T: for<'a> Deserialize<'a>>(path: &Path) -> Option<T> {
    let bytes = read_limited(path, FILE_LIMIT)?;
    serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).ok()
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn shell_open(target: &OsStr) -> Result<(), String> {
    let wtarget = wide(target);
    let result = unsafe { ShellExecuteW(HWND::default(), PCWSTR::null(), PCWSTR(wtarget.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if result.0 as isize > 32 { Ok(()) } else { Err(comum::tr("Não foi possível abrir o jogo.")) }
}

pub fn launch(game: &Game) -> Result<(), String> {
    match &game.launch {
        Launch::Uri(uri) => shell_open(OsStr::new(uri)).or_else(|error| {
            game.executable.as_ref().map_or(Err(error), |path| launch_exe(path, &game.install_dir))
        }),
        Launch::Executable(path) => launch_exe(path, &game.install_dir),
        Launch::Unavailable => Err(comum::tr("Não foi possível abrir o jogo.")),
    }
}

fn launch_exe(exe: &Path, install_dir: &Path) -> Result<(), String> {
    Command::new(exe).current_dir(exe.parent().unwrap_or(install_dir)).spawn()
        .map(|_| ()).map_err(|e| e.to_string())
}

pub fn open_store_page(id: u32) {
    let _ = shell_open(OsStr::new(&format!("https://{STEAM_STORE}/app/{id}/")));
}

pub fn open_folder(game: &Game) -> Result<(), String> {
    shell_open(game.install_dir.as_os_str())
}

struct RegistryKey(HKEY);
impl Drop for RegistryKey {
    fn drop(&mut self) { unsafe { let _ = RegCloseKey(self.0); } }
}

impl RegistryKey {
    fn open(root: HKEY, path: &str, view: REG_SAM_FLAGS) -> Option<Self> {
        let path = comum::wz(path);
        let mut key = HKEY::default();
        let result = unsafe { RegOpenKeyExW(root, PCWSTR(path.as_ptr()), 0, KEY_READ | view, &mut key) };
        (result == ERROR_SUCCESS).then_some(Self(key))
    }

    fn text(&self, name: &str) -> Option<String> {
        let name = comum::wz(name);
        let mut len = 0;
        unsafe {
            if RegGetValueW(self.0, PCWSTR::null(), PCWSTR(name.as_ptr()), RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ, None, None, Some(&mut len)) != ERROR_SUCCESS
                || len > 65_536 { return None; }
            let mut value = vec![0u16; (len as usize).div_ceil(2)];
            if RegGetValueW(self.0, PCWSTR::null(), PCWSTR(name.as_ptr()), RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ, None, Some(value.as_mut_ptr().cast()), Some(&mut len)) != ERROR_SUCCESS { return None; }
            let value = comum::from_w(&value);
            (!value.is_empty()).then_some(value)
        }
    }

    fn subkeys(&self) -> impl Iterator<Item = String> + '_ {
        (0..4096).map_while(|i| {
            let mut buffer = [0u16; 512];
            let mut len = buffer.len() as u32;
            let result = unsafe { RegEnumKeyExW(self.0, i, PWSTR(buffer.as_mut_ptr()), &mut len, None, PWSTR::null(), None, None) };
            if result == ERROR_SUCCESS { Some(comum::from_w(&buffer[..len as usize])) }
            else if result == ERROR_MORE_DATA { Some(String::new()) } else { None }
        }).filter(|name| !name.is_empty())
    }
}

fn registry_text(root: HKEY, path: &str, value: &str, view: REG_SAM_FLAGS) -> Option<String> {
    RegistryKey::open(root, path, view)?.text(value)
}

#[derive(Debug)]
enum Vdf {
    String(String),
    Object(Vec<(String, Vdf)>),
}

impl Vdf {
    fn get(&self, key: &str) -> Option<&Self> {
        self.members()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
    }
    fn string(&self) -> Option<&str> {
        if let Self::String(value) = self { Some(value) } else { None }
    }
    fn members(&self) -> Option<&[(String, Vdf)]> {
        if let Self::Object(fields) = self { Some(fields) } else { None }
    }
}

enum Token { Open, Close, Word(String) }

fn vdf_tokens(text: &str) -> Option<Vec<Token>> {
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    let mut tokens = Vec::new();
    while let Some(c) = chars.next() {
        if c.is_whitespace() { continue; }
        match c {
            '{' => tokens.push(Token::Open),
            '}' => tokens.push(Token::Close),
            '/' if chars.peek() == Some(&'/') => { for c in chars.by_ref() { if c == '\n' { break; } } }
            '"' => {
                let mut value = String::new();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' if matches!(chars.peek(), Some('\\' | '"')) => value.push(chars.next()?),
                        c => value.push(c),
                    }
                }
                tokens.push(Token::Word(value));
            }
            _ => {
                let mut value = String::from(c);
                while let Some(&next) = chars.peek() {
                    if next.is_whitespace() || matches!(next, '{' | '}') { break; }
                    value.push(chars.next()?);
                }
                tokens.push(Token::Word(value));
            }
        }
    }
    Some(tokens)
}

fn vdf(text: &str) -> Option<Vdf> {
    fn object(tokens: &mut impl Iterator<Item = Token>, depth: u8) -> Option<Vdf> {
        if depth > 16 { return None; }
        let mut fields = Vec::new();
        loop {
            match tokens.next() {
                Some(Token::Word(key)) => {
                    let value = match tokens.next()? {
                        Token::Word(text) => Vdf::String(text),
                        Token::Open => object(tokens, depth + 1)?,
                        Token::Close => return None,
                    };
                    fields.push((key, value));
                }
                Some(Token::Close) if depth > 0 => break,
                None if depth == 0 => break,
                _ => return None,
            }
        }
        Some(Vdf::Object(fields))
    }
    object(&mut vdf_tokens(text)?.into_iter(), 0)
}

fn read_vdf(path: &Path) -> Option<Vdf> {
    vdf(std::str::from_utf8(&read_limited(path, FILE_LIMIT)?).ok()?)
}

fn entries(path: &Path) -> impl Iterator<Item = fs::DirEntry> {
    fs::read_dir(path).into_iter().flatten().filter_map(Result::ok)
}

fn directories(path: &Path) -> impl Iterator<Item = PathBuf> {
    entries(path).filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink())).map(|entry| entry.path())
}

fn folder_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().trim().to_owned()
}

fn child_path(parent: &Path, name: &str) -> Option<PathBuf> {
    let relative = Path::new(name);
    if relative.as_os_str().is_empty() || !relative.components().all(|c| matches!(c, Component::Normal(_))) { return None; }
    Some(parent.join(relative))
}

fn inside_file(parent: &Path, value: &str) -> Option<PathBuf> {
    let value = value.trim_matches('"');
    let path = PathBuf::from(value);
    let path = if path.is_absolute() { path } else { child_path(parent, value)? };
    let target = fs::canonicalize(&path).ok()?;
    if target.starts_with(fs::canonicalize(parent).ok()?) && target.is_file() { Some(path) } else { None }
}

fn has_ext(path: &Path, suffix: &str) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case(suffix))
}

fn executable_in(root: &Path, name: &str) -> Option<PathBuf> {
    fn walk(path: &Path, depth: u8, budget: &mut usize, found: &mut Vec<(PathBuf, u64, u8)>) {
        for entry in entries(path) {
            if *budget == 0 { break; }
            *budget -= 1;
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_symlink() { continue; }
            let path = entry.path();
            let file = folder_name(&path).to_ascii_lowercase();
            if kind.is_dir() {
                // Pastas de binários comuns em Unreal, Unity e Xbox, sem descer em bibliotecas inteiras.
                if depth < 3 && ["bin", "win32", "win64", "x64", "game", "content"].iter().any(|stem| file.starts_with(stem)) {
                    walk(&path, depth + 1, budget, found);
                } else if depth == 0 && path.join("Binaries").is_dir() {
                    walk(&path.join("Binaries"), depth + 1, budget, found);
                }
            } else if kind.is_file() && has_ext(&path, "exe")
                && !["unins", "setup", "redist", "crash", "report", "helper", "launcher", "anticheat", "dedicated", "server", "installer", "config", "benchmark", "updat"].iter().any(|part| file.contains(part))
            {
                found.push((path, entry.metadata().map_or(0, |m| m.len()), depth));
            }
        }
    }
    let mut found = Vec::new();
    walk(root, 0, &mut 2_500, &mut found);
    let name = normalized_title(name);
    found.into_iter().max_by_key(|(path, size, depth)| {
        let filename = normalized_title(&path.file_stem().unwrap_or_default().to_string_lossy());
        let exact = !name.is_empty() && filename == name;
        let shipping = filename.ends_with("shipping");
        (exact, shipping, size / 65_536, 3 - depth)
    }).map(|(path, _, _)| path)
}

fn local_art(root: &Path, names: &[&str]) -> Option<PathBuf> {
    names.iter().map(|name| root.join(name)).find(|path| path.is_file())
}

fn hash_key(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))[..24].to_owned()
}

fn path_key(path: &Path) -> String {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()).to_string_lossy().to_lowercase()
}

fn game(store: Store, identity: &str, name: String, root: PathBuf, launch: Launch, executable: Option<PathBuf>) -> Game {
    let art = local_art(&root, &["cover.png", "cover.jpg", "boxart.jpg", "poster.jpg"]);
    let hero = local_art(&root, &["hero.jpg", "hero.png", "banner.jpg", "header.jpg"]);
    Game {
        id: format!("{}:{}", store.key(), identity), name, store, install_dir: root,
        launch, executable, art, hero, description: None, steam_appid: None,
    }
}

fn exe_launch(exe: Option<&PathBuf>) -> Launch {
    exe.map_or(Launch::Unavailable, |p| Launch::Executable(p.clone()))
}

fn steam_roots() -> Vec<PathBuf> {
    let from_registry = [(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath", REG_SAM_FLAGS(0)),
        (HKEY_LOCAL_MACHINE, r"Software\Valve\Steam", "InstallPath", KEY_WOW64_32KEY)]
        .into_iter().filter_map(|(root, path, name, view)| registry_text(root, path, name, view).map(PathBuf::from));
    from_registry.chain(["ProgramFiles(x86)", "ProgramFiles"].into_iter().filter_map(env_path).map(|p| p.join("Steam")))
        .filter(|root| root.join("steamapps").is_dir()).collect()
}

fn steam_libraries(root: &Path) -> BTreeSet<PathBuf> {
    let mut libraries = BTreeSet::from([root.to_path_buf()]);
    if let Some(vdf) = read_vdf(&root.join("steamapps").join("libraryfolders.vdf")) {
        if let Some(fields) = vdf.get("libraryfolders").and_then(Vdf::members) {
            libraries.extend(fields.iter().filter(|(k, _)| k.parse::<u32>().is_ok()).filter_map(|(_, v)| {
                let path = PathBuf::from(v.string().or_else(|| v.get("path")?.string())?);
                path.is_absolute().then_some(path)
            }));
        }
    }
    libraries
}

fn steam_images(root: &Path, id: u32) -> (Option<PathBuf>, Option<PathBuf>) {
    let cache = root.join("appcache").join("librarycache");
    let files = |filenames: &[&str], old: &[&str]| {
        let folder = cache.join(id.to_string());
        local_art(&folder, filenames)
            .or_else(|| directories(&folder).take(16).find_map(|sub| local_art(&sub, filenames)))
            .or_else(|| old.iter().map(|suffix| cache.join(format!("{id}_{suffix}"))).find(|path| path.is_file()))
    };
    (files(&["library_600x900.jpg", "library_capsule.jpg", "library_600x900_2x.jpg"], &["library_600x900.jpg", "library_capsule.jpg"]),
     files(&["library_hero.jpg", "library_hero_2x.jpg", "header.jpg"], &["library_hero.jpg", "header.jpg"]))
}

fn steam_games(root: &Path) -> Vec<Game> {
    let mut games = Vec::new();
    for library in steam_libraries(root) {
        let steamapps = library.join("steamapps");
        for entry in entries(&steamapps).take(12_000) {
            let path = entry.path();
            if !has_ext(&path, "acf") || !folder_name(&path).starts_with("appmanifest_") { continue; }
            let Some(vdf) = read_vdf(&path) else { continue };
            let Some(state) = vdf.get("AppState") else { continue };
            let field = |key| state.get(key)?.string();
            let (Some(id), Some(name), Some(directory)) = (
                field("appid").and_then(|id| id.parse::<u32>().ok()),
                field("name"),
                field("installdir").and_then(|name| child_path(&steamapps.join("common"), name)),
            ) else { continue };
            if !directory.is_dir()
                || field("AppType").or_else(|| field("type")).is_some_and(|kind| {
                    ["tool", "dlc", "application", "config", "driver", "video", "hardware", "demo", "music"]
                        .iter().any(|known| kind.eq_ignore_ascii_case(known))
                })
                || ["Steamworks Common Redistributables", "Steam Linux Runtime", "Proton "].iter().any(|prefix| name.starts_with(prefix))
            {
                continue;
            }
            let executable = executable_in(&directory, name);
            let mut game = game(Store::Steam, &id.to_string(), name.to_owned(), directory, Launch::Uri(format!("steam://rungameid/{id}")), executable);
            let (art, hero) = steam_images(root, id);
            game.art = art.or(game.art);
            game.hero = hero.or(game.hero);
            game.steam_appid = Some(id);
            games.push(game);
        }
    }
    games
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|p| !p.is_empty()).map(PathBuf::from)
}

fn epic_games(program_data: &Path) -> Vec<Game> {
    let manifests = program_data.join(r"Epic\EpicGamesLauncher\Data\Manifests");
    entries(&manifests).take(8_000).filter_map(|entry| {
        let path = entry.path();
        if !has_ext(&path, "item") { return None; }
        let manifest: Value = json_file(&path)?;
        let value = |key| manifest.get(key).and_then(Value::as_str).filter(|text| !text.trim().is_empty());
        let directory = PathBuf::from(value("InstallLocation")?);
        let app = value("AppName")?;
        let name = value("DisplayName").unwrap_or(app);
        if !directory.is_dir() || name.starts_with("Unreal Engine")
            || manifest.get("bIsIncompleteInstall").and_then(Value::as_bool) == Some(true)
            || manifest.get("bIsApplication").and_then(Value::as_bool) == Some(false) { return None; }
        let executable = value("LaunchExecutable").and_then(|exe| inside_file(&directory, exe)).or_else(|| executable_in(&directory, name));
        let namespace = value("CatalogNamespace");
        let item = value("CatalogItemId");
        let launch = match (namespace, item) {
            (Some(ns), Some(item)) => Launch::Uri(format!("com.epicgames.launcher://apps/{}%3A{}%3A{}?action=launch&silent=true", comum::rede::url_encode(ns), comum::rede::url_encode(item), comum::rede::url_encode(app))),
            _ => exe_launch(executable.as_ref()),
        };
        let key = hash_key(&format!("{}:{app}", namespace.unwrap_or("")));
        let mut found = game(Store::Epic, &key, name.to_owned(), directory, launch, executable);
        found.description = value("Description").and_then(clean_description);
        Some(found)
    }).collect()
}

fn registry_games(store: Store, subkey: &str) -> Vec<Game> {
    let mut out = Vec::new();
    for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
        let Some(base) = RegistryKey::open(HKEY_LOCAL_MACHINE, subkey, view) else { continue };
        for id in base.subkeys() {
            let Some(entry) = RegistryKey::open(base.0, &id, view) else { continue };
            let Some(directory) = entry.text(if store == Store::Gog { "path" } else { "InstallDir" }).map(PathBuf::from).filter(|p| p.is_dir()) else { continue };
            let name = entry.text("gameName").or_else(|| entry.text("DisplayName")).unwrap_or_else(|| folder_name(&directory));
            let executable = entry.text("exe").and_then(|exe| inside_file(&directory, &exe)).or_else(|| executable_in(&directory, &name));
            let launch = if store == Store::Ubisoft && id.bytes().all(|b| b.is_ascii_digit()) {
                Launch::Uri(format!("uplay://launch/{id}/0"))
            } else {
                exe_launch(executable.as_ref())
            };
            out.push(game(store, &hash_key(&id), name, directory, launch, executable));
        }
    }
    out
}

fn shelf_store(name: &str) -> Option<Store> {
    Some(match name.to_lowercase().as_str() {
        "xbox" | "xboxgames" | "xbox games" => Store::Xbox,
        "ea games" | "origin games" => Store::Ea,
        "gog games" | "gog galaxy" | "gog" => Store::Gog,
        "epic games" | "epic" => Store::Epic,
        "ubisoft games" | "ubisoft" | "uplay" => Store::Ubisoft,
        "games" | "jeux" | "rockstar games" | "amazon games" | "battle.net" => Store::Local,
        _ => return None,
    })
}

fn folder_game(directory: &Path, store: Store, picked: Option<PathBuf>) -> Option<Game> {
    let name = folder_name(directory);
    let executable = picked.or_else(|| executable_in(directory, &name))?;
    let key = hash_key(&path_key(directory));
    Some(game(store, &key, name, directory.to_path_buf(), Launch::Executable(executable.clone()), Some(executable)))
}

fn auxiliary_directory(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["bin", "bin32", "bin64", "binaries", "win32", "win64", "x86", "x64", "engine",
        "redist", "_commonredist", "redistributables", "support", "tools", "launcher",
        "data", "game", "content", "plugins", "directx", "vcredist", "__installer"]
        .contains(&n.as_str())
}

fn shelf(path: &Path, store: Store, depth: u8, manual: bool, out: &mut Vec<Game>) {
    if depth > 2 { return; }
    let own_shelf = shelf_store(&folder_name(path));
    let store = own_shelf.filter(|_| store == Store::Local).unwrap_or(store);
    let children: Vec<_> = directories(path).take(1_000)
        .filter(|child| !auxiliary_directory(&folder_name(child))).collect();
    if own_shelf.is_none() && manual {
        let candidate = folder_game(path, store, None);
        let has_direct_exe = candidate.as_ref().and_then(|game| game.executable.as_ref()).and_then(|exe| exe.parent()) == Some(path);
        if has_direct_exe {
            out.extend(candidate);
            return;
        }
        let found: Vec<_> = children.iter().filter_map(|child| folder_game(child, store, None)).collect();
        if found.len() >= 2 {
            out.extend(found);
            return;
        }
        if let Some(game) = candidate {
            out.push(game);
            return;
        }
    }
    for entry in children {
        let name = folder_name(&entry);
        if entry.is_dir() && shelf_store(&name).is_some() {
            shelf(&entry, store, depth + 1, manual, out);
        } else if let Some(detected) = folder_game(&entry, store, None) {
            out.push(detected);
        }
    }
}

fn common_shelves() -> Vec<PathBuf> {
    let dirs = ["ProgramFiles", "ProgramFiles(x86)"].into_iter().filter_map(env_path).flat_map(|root| {
        ["EA Games", "Origin Games", "GOG Games", "Epic Games", "Ubisoft Games", "Rockstar Games"].map(|folder| root.join(folder))
    });
    let drives = unsafe { GetLogicalDrives() };
    let fixed = (0..26).filter(move |&i| drives & (1 << i) != 0).filter_map(|i| {
        let path = format!("{}:\\", (b'A' + i as u8) as char);
        let w = comum::wz(&path);
        (unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) } == 3).then_some(PathBuf::from(path))
    });
    dirs.chain(fixed.flat_map(|root| ["XboxGames", "Games", "Jeux", "EA Games", "GOG Games", "Epic Games", "Ubisoft Games"].map(|folder| root.join(folder))))
        .filter(|root| root.is_dir()).collect()
}

pub fn scan(manual_folders: &[PathBuf]) -> Vec<Game> {
    let mut out = Vec::new();
    for root in steam_roots() { out.extend(steam_games(&root)); }
    if let Some(program_data) = env_path("ProgramData") { out.extend(epic_games(&program_data)); }
    out.extend(registry_games(Store::Gog, r"SOFTWARE\GOG.com\Games"));
    out.extend(registry_games(Store::Ubisoft, r"SOFTWARE\Ubisoft\Launcher\Installs"));
    for path in common_shelves() { shelf(&path, Store::Local, 0, false, &mut out); }
    for path in manual_folders {
        if path.is_file() && has_ext(path, "exe") {
            if let Some(game) = path.parent().and_then(|p| folder_game(p, Store::Local, Some(path.clone()))) { out.push(game); }
        } else if path.is_dir() {
            shelf(path, Store::Local, 0, true, &mut out);
        }
    }
    let (mut ids, mut folders) = (HashSet::new(), HashSet::new());
    out.retain(|game| ids.insert(game.id.clone()) && folders.insert(path_key(&game.install_dir)));
    for game in &mut out {
        if let Some(meta) = cached_metadata(game) {
            game.art = game.art.take().or(meta.art);
            game.hero = game.hero.take().or(meta.hero);
            game.description = game.description.take().or(meta.description);
        }
    }
    out.sort_by_cached_key(|game| game.name.to_lowercase());
    out
}

const STEAM_STORE: &str = "store.steampowered.com";
const STEAM_API: &str = "api.steampowered.com";
const STEAM_IMAGES: &str = "shared.akamai.steamstatic.com";
const REQUEST_AGENT: &str = "WacOSGames/1.0";
const IMAGE_LIMIT: usize = 8 * 1024 * 1024;

fn normalized_title(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn clean_description(text: &str) -> Option<String> {
    let mut cleaned = String::new();
    let mut tag = false;
    for c in text.chars().take(6_000) {
        match c {
            '<' => { tag = true; cleaned.push(' '); }
            '>' if tag => { tag = false; }
            c if !tag && !c.is_control() => cleaned.push(c),
            _ => {}
        }
    }
    for (entity, value) in [("&amp;", "&"), ("&quot;", "\""), ("&#39;", "'"), ("&apos;", "'"), ("&nbsp;", " "), ("&lt;", "<"), ("&gt;", ">")] {
        cleaned = cleaned.replace(entity, value);
    }
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    (!cleaned.is_empty()).then_some(cleaned)
}

fn steam_language() -> &'static str {
    match comum::idioma::code() {
        "fr" => "french", "pt" => "brazilian", "de" => "german", "es" => "spanish",
        "it" => "italian", "ja" => "japanese", "ko" => "koreana", "pl" => "polish",
        "ru" => "russian", "tr" => "turkish", "vi" => "vietnamese", "zh" | "zh-Hans" => "schinese",
        _ => "english",
    }
}

fn cache_dir(game: &Game) -> PathBuf {
    comum::data_path("games-metadata").join(hash_key(&game.id))
}

fn cache_description(game: &Game) -> PathBuf {
    cache_dir(game).join(format!("{}.json", steam_language()))
}

pub fn cached_metadata(game: &Game) -> Option<Metadata> {
    let mut meta: Metadata = json_file(&cache_description(game)).unwrap_or_default();
    let directory = cache_dir(game);
    meta.art = meta.art.filter(|p| p.starts_with(&directory) && p.is_file()).or_else(|| local_art(&directory, &["cover.jpg", "cover.png", "cover.webp"]));
    meta.hero = meta.hero.filter(|p| p.starts_with(&directory) && p.is_file()).or_else(|| local_art(&directory, &["hero.jpg", "hero.png", "hero.webp"]));
    (meta.art.is_some() || meta.hero.is_some() || meta.description.is_some() || meta.store_url.is_some()).then_some(meta)
}

fn request_json(host: &str, path: &str) -> Option<Value> {
    let bytes = comum::rede::get(host, path, REQUEST_AGENT, FILE_LIMIT as usize)?;
    if bytes.len() as u64 > FILE_LIMIT { return None; }
    serde_json::from_slice(&bytes).ok()
}

fn steam_items(method: &str, input: Value) -> Option<Vec<Value>> {
    let encoded = comum::rede::url_encode(&input.to_string());
    let data = request_json(STEAM_API, &format!("/{method}/v1/?input_json={encoded}"))?;
    data.get("response")?.get("store_items")?.as_array().cloned()
}

fn find_remote_app(name: &str) -> Option<Value> {
    let normalized = normalized_title(name);
    if normalized.len() < 3 { return None; }
    let items = steam_items("IStoreQueryService/SearchSuggestions", serde_json::json!({
        "context": { "language": steam_language(), "country_code": "US" },
        "query": { "start": 0, "count": 10, "filters": { "type_filters": { "include_games": true } } },
        "search_term": name,
        "data_request": { "include_assets": true },
    }))?;
    let mut exact = items.into_iter().filter(|item| {
        item.get("type").and_then(Value::as_u64) == Some(0) &&
            item.get("name").and_then(Value::as_str).is_some_and(|s| normalized_title(s) == normalized)
    });
    let item = exact.next()?;
    exact.next().is_none().then_some(item)
}

fn asset_url(item: &Value, kinds: &[&str]) -> Option<String> {
    let assets = item.get("assets")?;
    let pattern = assets.get("asset_url_format")?.as_str()?;
    let file = kinds.iter().find_map(|name| assets.get(name).and_then(Value::as_str))?;
    if !pattern.contains("${FILENAME}") || file.contains(['/', '\\']) || pattern.contains("..") { return None; }
    Some(format!("https://{STEAM_IMAGES}/store_item_assets/{}", pattern.replace("${FILENAME}", file)))
}

fn download_art(url: &str, directory: &Path, filename: &str) -> Option<PathBuf> {
    let (host, suffix) = url.strip_prefix("https://")?.split_once('/')?;
    if !matches!(host, STEAM_IMAGES | "cdn.cloudflare.steamstatic.com" | "cdn.akamai.steamstatic.com" | "media.steampowered.com") || suffix.contains("..") {
        return None;
    }
    let body = comum::rede::get(host, &format!("/{suffix}"), REQUEST_AGENT, IMAGE_LIMIT)?;
    if body.len() < 4096 || body.len() > IMAGE_LIMIT { return None; }
    let ext = if body.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "jpg"
    } else if body.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if body.starts_with(b"RIFF") && body.get(8..12) == Some(b"WEBP") {
        "webp"
    } else {
        return None;
    };
    let path = directory.join(format!("{filename}.{ext}"));
    atomic_write(&path, &body).ok()?;
    Some(path)
}

pub fn fetch_metadata(game: &Game) -> Option<Metadata> {
    let mut meta = cached_metadata(game).unwrap_or_default();
    if meta.description.is_some() && (meta.art.is_some() || game.art.is_some()) && (meta.hero.is_some() || game.hero.is_some()) {
        return Some(meta);
    }
    // Associamos outros catálogos apenas a um único resultado Steam de título exato.
    let mut item = if game.steam_appid.is_none() { find_remote_app(&game.name) } else { None };
    let id = game.steam_appid.or_else(|| u32::try_from(item.as_ref()?.get("appid")?.as_u64()?).ok());
    let Some(id) = id else {
        return cached_metadata(game);
    };
    let details = request_json(STEAM_STORE, &format!("/api/appdetails?appids={id}&l={}", steam_language()));
    let details = details.as_ref().and_then(|root| root.get(id.to_string())).and_then(|entry| {
        if entry.get("success")?.as_bool()? { entry.get("data") } else { None }
    });
    if let Some(details) = details {
        if details.get("type").and_then(Value::as_str) != Some("game")
            || details.get("steam_appid").and_then(Value::as_u64) != Some(id as u64) {
            return cached_metadata(game);
        }
        meta.description = details.get("short_description").and_then(Value::as_str).and_then(clean_description).or(meta.description);
        meta.developers = details.get("developers").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        meta.genres = details.get("genres").and_then(Value::as_array).into_iter().flatten().filter_map(|row| row.get("description")?.as_str()).map(str::to_owned).collect();
        meta.release_date = details.get("release_date").and_then(|row| row.get("date")?.as_str()).filter(|date| !date.trim().is_empty()).map(str::to_owned);
    }
    meta.store_url = Some(format!("https://{STEAM_STORE}/app/{id}/"));
    if (game.art.is_none() && meta.art.is_none()) || (game.hero.is_none() && meta.hero.is_none()) {
        if item.is_none() {
            item = steam_items("IStoreBrowseService/GetItems", serde_json::json!({
                "ids": [{ "appid": id }],
                "context": { "language": steam_language(), "country_code": "US" },
                "data_request": { "include_assets": true },
            })).and_then(|items| items.into_iter().find(|row| row.get("appid").and_then(Value::as_u64) == Some(id as u64)));
        }
        let directory = cache_dir(game);
        let from_item = |kinds: &[&str], name| item.as_ref().and_then(|item| download_art(&asset_url(item, kinds)?, &directory, name));
        if game.art.is_none() && meta.art.is_none() {
            meta.art = from_item(&["library_capsule", "library_capsule_2x"], "cover").or_else(|| {
                download_art(&format!("https://{STEAM_IMAGES}/steam/apps/{id}/library_600x900.jpg"), &directory, "cover")
            });
        }
        if game.hero.is_none() && meta.hero.is_none() {
            meta.hero = from_item(&["library_hero", "library_hero_2x"], "hero").or_else(|| {
                download_art(details?.get("header_image")?.as_str()?, &directory, "hero")
            });
        }
    }
    if let Ok(bytes) = serde_json::to_vec(&meta) {
        let _ = atomic_write(&cache_description(game), &bytes);
    }
    Some(meta)
}

#[cfg(test)]
pub(crate) mod fixture {
    use super::*;

    pub struct Tree(PathBuf);
    impl Tree {
        pub fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let directory = std::env::temp_dir().join(format!("wacos-jeux-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&directory).unwrap();
            Self(directory)
        }

        pub fn path(&self, path: &str) -> PathBuf { self.0.join(path) }

        pub fn write(&self, rel: &str, data: impl AsRef<[u8]>) {
            let path = self.path(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap();
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }
}

#[cfg(test)]
mod tests {
    use super::{fixture::Tree, *};

    #[test]
    fn launch_history_round_trips_with_existing_preferences() {
        let tree = Tree::new();
        let settings = "games.json";
        tree.write(settings, r#"{"favorites":["steam:620"],"manual_folders":["Arcade"]}"#);
        let path = tree.path(settings);
        let mut prefs: Preferences = json_file(&path).unwrap();
        assert!(prefs.recently_played.is_empty());

        prefs.record_launch("steam:620");
        prefs.record_launch("epic:game");
        prefs.record_launch("steam:620");
        atomic_write(&path, &serde_json::to_vec(&prefs).unwrap()).unwrap();

        let saved: Preferences = json_file(&path).unwrap();
        assert_eq!(saved.recently_played, ["steam:620", "epic:game"]);
        assert!(saved.favorites.contains("steam:620"));
        assert_eq!(saved.manual_folders, [PathBuf::from("Arcade")]);
    }

    #[test]
    fn steam_scans_multiple_libraries_and_prefers_local_client_art() {
        let tree = Tree::new();
        let extra = tree.path("other").to_string_lossy().replace('\\', r"\\");
        tree.write("steam/steamapps/libraryfolders.vdf", format!(r#""libraryfolders" {{ "1" {{ "path" "{extra}" "apps" {{ "620" "0" }} }} }}"#));
        tree.write("other/steamapps/appmanifest_620.acf", r#""AppState" { "appid" "620" "name" "Portal 2" "installdir" "Portal 2" "AppType" "game" }"#);
        tree.write("other/steamapps/common/Portal 2/portal2.exe", []);
        tree.write("steam/steamapps/appmanifest_10.acf", r#""AppState" { "appid" "10" "name" "SDK" "installdir" "SDK" "AppType" "Tool" }"#);
        tree.write("steam/steamapps/common/SDK/sdk.exe", []);
        tree.write("steam/appcache/librarycache/620/abc/library_600x900.jpg", []);
        tree.write("steam/appcache/librarycache/620_library_hero.jpg", []);
        let games = steam_games(&tree.path("steam"));
        assert_eq!(games.len(), 1);
        let game = &games[0];
        assert_eq!(game.steam_appid, Some(620));
        assert!(game.art.as_ref().unwrap().ends_with("abc/library_600x900.jpg"));
        assert!(game.hero.as_ref().unwrap().ends_with("620_library_hero.jpg"));
        assert!(matches!(&game.launch, Launch::Uri(uri) if uri == "steam://rungameid/620"));
    }

    #[test]
    fn epic_manifest_excludes_partial_installs_and_uses_verified_executable() {
        let tree = Tree::new();
        tree.write("Installed/Game.exe", []);
        let base = "Epic/EpicGamesLauncher/Data/Manifests";
        let manifest = serde_json::json!({
            "DisplayName": "The Real Game", "AppName": "game", "InstallLocation": tree.path("Installed"),
            "CatalogNamespace": "namespace", "CatalogItemId": "item", "LaunchExecutable": "Game.exe",
        });
        tree.write(&format!("{base}/game.item"), manifest.to_string());
        let mut partial = manifest.clone();
        partial["bIsIncompleteInstall"] = Value::Bool(true);
        tree.write(&format!("{base}/partial.item"), partial.to_string());
        let games = epic_games(&tree.path(""));
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].executable.as_ref(), Some(&tree.path("Installed/Game.exe")));
        assert!(matches!(&games[0].launch, Launch::Uri(uri) if uri.contains("namespace%3Aitem%3Agame")));
        assert!(inside_file(&tree.path("Installed"), "../outside.exe").is_none());
    }

    #[test]
    fn manual_collection_and_nested_executable_are_distinct() {
        let tree = Tree::new();
        tree.write("Arcade/TwoGames/GameA.exe", []);
        tree.write("Arcade/Foo/Foo.exe", []);
        tree.write("Arcade/GameData/bin/x64/ArcadeRuntime.exe", []);
        tree.write("Portable/bin/x64/Portable.exe", []);
        let mut games = Vec::new();
        shelf(&tree.path("Arcade"), Store::Local, 0, true, &mut games);
        let names: HashSet<_> = games.iter().map(|g| g.name.as_str()).collect();
        assert!(names.contains("TwoGames") && names.contains("Foo") && !names.contains("Arcade"));
        shelf(&tree.path("Portable"), Store::Local, 0, true, &mut games);
        let portable = games.iter().find(|g| g.name == "Portable").unwrap();
        assert!(matches!(&portable.launch, Launch::Executable(p) if p.ends_with("bin/x64/Portable.exe")));
    }

    #[test]
    fn metadata_description_and_art_ignore_unusable_data() {
        assert_eq!(clean_description("A &amp; B. <b>Play</b> now."), Some("A & B. Play now.".into()));
        assert!(clean_description("<b> </b>").is_none());
        let item = serde_json::json!({"assets":{"asset_url_format":"steam/apps/620/abc/${FILENAME}","library_capsule":"capsule.jpg"}});
        assert_eq!(asset_url(&item, &["library_capsule"]).as_deref(), Some("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/620/abc/capsule.jpg"));
    }
}
