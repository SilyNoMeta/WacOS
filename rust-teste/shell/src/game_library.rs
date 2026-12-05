//! Jogos instalados, detectados localmente pelo Launchpad. Nenhuma consulta à rede.

use comum::windows::core::{PCWSTR, PWSTR};
use comum::windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS, HWND};
use comum::windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use comum::windows::Win32::System::Registry::*;
use comum::windows::Win32::UI::Shell::ShellExecuteW;
use comum::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

mod indexed;
pub(crate) use indexed::indexed_candidate_name;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Store {
    Steam,
    Epic,
    Gog,
    Ubisoft,
    Xbox,
    Ea,
    Local,
}

impl Store {
    fn key(self) -> &'static str {
        match self {
            Self::Steam => "steam",
            Self::Epic => "epic",
            Self::Gog => "gog",
            Self::Ubisoft => "ubisoft",
            Self::Xbox => "xbox",
            Self::Ea => "ea",
            Self::Local => "local",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Launch {
    Uri(String),
    Executable(PathBuf),
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Game {
    pub id: String,
    pub name: String,
    pub store: Store,
    pub install_dir: PathBuf,
    pub launch: Launch,
    pub executable: Option<PathBuf>,
    pub art: Option<PathBuf>,
    working_dir: Option<PathBuf>,
    arguments: Option<String>,
    #[serde(default)]
    manifest_executable: bool,
}

impl Game {
    pub(crate) fn executable_command(&self) -> Option<(&Path, &str, &Path)> {
        let exe = match &self.launch {
            Launch::Executable(exe) => exe,
            Launch::Uri(_) => self.verified_uri_executable()?,
            Launch::Unavailable => return None,
        };
        Some((
            exe,
            self.arguments.as_deref().unwrap_or_default(),
            self.working_dir(exe),
        ))
    }

    fn verified_uri_executable(&self) -> Option<&Path> {
        let exe = self.executable.as_deref()?;
        let stem = exe.file_stem()?.to_str()?;
        let title_match = matches_game_title(&normalized_title(stem), &normalized_title(&self.name));
        if auxiliary_executable(stem) || (!self.manifest_executable && !title_match) {
            return None;
        }
        let root = self.install_dir.canonicalize().ok()?;
        let file = exe.canonicalize().ok()?;
        file.starts_with(root).then_some(exe)
    }

    fn working_dir<'a>(&'a self, exe: &'a Path) -> &'a Path {
        self.working_dir.as_deref().or_else(|| exe.parent()).unwrap_or(&self.install_dir)
    }

    pub fn direct_executable(&self) -> Option<&Path> {
        let Launch::Executable(exe) = &self.launch else {
            return None;
        };
        if self
            .arguments
            .as_ref()
            .is_some_and(|args| !args.trim().is_empty())
            || self
                .working_dir
                .as_ref()
                .is_some_and(|cwd| Some(cwd.as_path()) != exe.parent())
        {
            return None;
        }
        Some(exe)
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Metadata {
    art: Option<PathBuf>,
}

fn shell_data(name: &str) -> Option<PathBuf> {
    Some(env_path("APPDATA")?.join("Shell").join(name))
}

const FILE_LIMIT: u64 = 4 * 1024 * 1024;
fn read_limited(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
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
    let result = unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR::null(),
            PCWSTR(wtarget.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize > 32 {
        Ok(())
    } else {
        Err(comum::tr("Não foi possível abrir o jogo."))
    }
}

pub fn launch(game: &Game) -> Result<(), String> {
    match &game.launch {
        Launch::Uri(uri) => shell_open(OsStr::new(uri)).or_else(|error| {
            game.executable
                .as_ref()
                .map_or(Err(error), |path| launch_exe(game, path))
        }),
        Launch::Executable(path) => launch_exe(game, path),
        Launch::Unavailable => Err(comum::tr("Não foi possível abrir o jogo.")),
    }
}

fn launch_exe(game: &Game, exe: &Path) -> Result<(), String> {
    let mut command = Command::new(exe);
    command.current_dir(game.working_dir(exe));
    if let Some(arguments) = &game.arguments {
        command.raw_arg(arguments);
    }
    command.spawn().map(|_| ()).map_err(|e| e.to_string())
}

struct RegistryKey(HKEY);
impl Drop for RegistryKey {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

impl RegistryKey {
    fn open(root: HKEY, path: &str, view: REG_SAM_FLAGS) -> Option<Self> {
        let path = comum::wz(path);
        let mut key = HKEY::default();
        let result =
            unsafe { RegOpenKeyExW(root, PCWSTR(path.as_ptr()), 0, KEY_READ | view, &mut key) };
        (result == ERROR_SUCCESS).then_some(Self(key))
    }

    fn text(&self, name: &str) -> Option<String> {
        let name = comum::wz(name);
        let mut len = 0;
        unsafe {
            if RegGetValueW(
                self.0,
                PCWSTR::null(),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                None,
                None,
                Some(&mut len),
            ) != ERROR_SUCCESS
                || len > 65_536
            {
                return None;
            }
            let mut value = vec![0u16; (len as usize).div_ceil(2)];
            if RegGetValueW(
                self.0,
                PCWSTR::null(),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                None,
                Some(value.as_mut_ptr().cast()),
                Some(&mut len),
            ) != ERROR_SUCCESS
            {
                return None;
            }
            let value = comum::from_w(&value);
            (!value.is_empty()).then_some(value)
        }
    }

    fn subkeys(&self) -> impl Iterator<Item = String> + '_ {
        (0..4096)
            .map_while(|i| {
                let mut buffer = [0u16; 512];
                let mut len = buffer.len() as u32;
                let result = unsafe {
                    RegEnumKeyExW(
                        self.0,
                        i,
                        PWSTR(buffer.as_mut_ptr()),
                        &mut len,
                        None,
                        PWSTR::null(),
                        None,
                        None,
                    )
                };
                if result == ERROR_SUCCESS {
                    Some(comum::from_w(&buffer[..len as usize]))
                } else if result == ERROR_MORE_DATA {
                    Some(String::new())
                } else {
                    None
                }
            })
            .filter(|name| !name.is_empty())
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
        self.members()?
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    }
    fn string(&self) -> Option<&str> {
        if let Self::String(value) = self {
            Some(value)
        } else {
            None
        }
    }
    fn members(&self) -> Option<&[(String, Vdf)]> {
        if let Self::Object(fields) = self {
            Some(fields)
        } else {
            None
        }
    }
}

enum Token {
    Open,
    Close,
    Word(String),
}

fn vdf_tokens(text: &str) -> Option<Vec<Token>> {
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    let mut tokens = Vec::new();
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            continue;
        }
        match c {
            '{' => tokens.push(Token::Open),
            '}' => tokens.push(Token::Close),
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '"' => {
                let mut value = String::new();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' if matches!(chars.peek(), Some('\\' | '"')) => {
                            value.push(chars.next()?)
                        }
                        c => value.push(c),
                    }
                }
                tokens.push(Token::Word(value));
            }
            _ => {
                let mut value = String::from(c);
                while let Some(&next) = chars.peek() {
                    if next.is_whitespace() || matches!(next, '{' | '}') {
                        break;
                    }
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
        if depth > 16 {
            return None;
        }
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
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
}

fn directories(path: &Path) -> impl Iterator<Item = PathBuf> {
    entries(path)
        .filter(|entry| {
            entry
                .file_type()
                .is_ok_and(|t| t.is_dir() && !t.is_symlink())
        })
        .map(|entry| entry.path())
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .trim()
        .to_owned()
}

fn child_path(parent: &Path, name: &str) -> Option<PathBuf> {
    let relative = Path::new(name);
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return None;
    }
    Some(parent.join(relative))
}

fn inside_file(parent: &Path, value: &str) -> Option<PathBuf> {
    let value = value.trim_matches('"');
    let path = PathBuf::from(value);
    let path = if path.is_absolute() {
        path
    } else {
        child_path(parent, value)?
    };
    let target = fs::canonicalize(&path).ok()?;
    if target.starts_with(fs::canonicalize(parent).ok()?) && target.is_file() {
        Some(path)
    } else {
        None
    }
}

fn has_ext(path: &Path, suffix: &str) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(suffix))
}

fn client_or_tool(name: &str) -> bool {
    let name = normalized_title(name);
    matches!(
        name.as_str(),
        "steam"
            | "steamclient"
            | "steamworkscommonredistributables"
            | "steamvr"
            | "epicgameslauncher"
            | "epicgames"
            | "goggalaxy"
            | "galaxyclient"
            | "ubisoftconnect"
            | "uplay"
            | "eadesktop"
            | "eaapp"
            | "origin"
            | "rockstargameslauncher"
            | "socialclub"
            | "socialclubhelper"
            | "battlenet"
            | "amazongames"
            | "hoyoplay"
            | "hyp"
            | "hypworker"
            | "mihoyolauncher"
            | "riotclientservices"
            | "riotclient"
            | "xbox"
            | "gamebar"
            | "fpsmonitor"
            | "losslessscaling"
            | "mydockfinder"
            | "tegrarcmgui"
            | "modorganizer"
            | "modorganizer2"
            | "mo2"
            | "vortex"
            | "reshade"
            | "rapidcrc"
            | "cdumm"
            | "cdumm3"
            | "sigmagames"
            | "cemu"
            | "dolphin"
            | "duckstation"
            | "mame"
            | "pcsx2"
            | "retroarch"
            | "rpcs3"
            | "ryujinx"
            | "sudachi"
            | "suyu"
            | "xenia"
            | "yuzu"
    ) || [
        "steamlinuxruntime",
        "protonexperimental",
        "protonhotfix",
        "unrealengine",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

fn auxiliary_executable(stem: &str) -> bool {
    let name = normalized_title(stem);
    client_or_tool(stem)
        || [
            "unins",
            "uninstall",
            "vcredist",
            "dxsetup",
            "crashreport",
            "crashhandler",
            "easyanticheat",
            "ue4prereq",
            "ueprereq",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || [
            "switcher",
            "dedicatedserver",
            "protocolselector",
            "anticheat",
            "installer",
            "updater",
            "helper",
            "modmanager",
            "saveeditor",
            "saveeditorstandalone",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
        || matches!(
            name.as_str(),
            "setup"
                | "config"
                | "configurator"
                | "settings"
                | "update"
                | "launcher"
                | "benchmark"
                | "7z"
                | "hpatchz"
        )
        || stem.to_ascii_lowercase().ends_with("_be")
}

fn matches_game_title(stem: &str, title: &str) -> bool {
    !title.is_empty() && (stem == title || title.strip_suffix("game") == Some(stem))
}

fn executable_in(root: &Path, name: &str) -> Option<PathBuf> {
    fn walk(
        path: &Path,
        title: &str,
        depth: u8,
        budget: &mut usize,
        found: &mut Vec<(PathBuf, u64, u8)>,
    ) {
        for entry in entries(path) {
            if *budget == 0 {
                break;
            }
            *budget -= 1;
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            let path = entry.path();
            let file = folder_name(&path).to_ascii_lowercase();
            if kind.is_dir() {
                // Pastas de binários comuns em Unreal, Unity e Xbox, sem descer em bibliotecas inteiras.
                let alias = normalized_title(&file);
                let game_folder = alias == title || alias.strip_suffix("game") == Some(title);
                if depth < 3
                    && (game_folder
                        || ["bin", "win32", "win64", "x64", "game", "content"]
                            .iter()
                            .any(|stem| file.starts_with(stem)))
                {
                    walk(&path, title, depth + 1, budget, found);
                } else if depth == 0 && path.join("Binaries").is_dir() {
                    walk(&path.join("Binaries"), title, depth + 1, budget, found);
                }
            } else if kind.is_file()
                && has_ext(&path, "exe")
                && !auxiliary_executable(&path.file_stem().unwrap_or_default().to_string_lossy())
            {
                found.push((path, entry.metadata().map_or(0, |m| m.len()), depth));
            }
        }
    }
    let name = normalized_title(name);
    let mut found = Vec::new();
    walk(root, &name, 0, &mut 2_500, &mut found);
    found
        .into_iter()
        .max_by_key(|(path, size, depth)| {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let filename = normalized_title(&stem);
            let exact = matches_game_title(&filename, &name);
            let shipping = filename.ends_with("shipping");
            let bootstrap = filename.starts_with("play")
                || filename.ends_with("start")
                || filename.ends_with("launcher");
            (
                exact,
                shipping,
                !bootstrap,
                size / 65_536,
                3 - depth,
                path.to_path_buf(),
            )
        })
        .map(|(path, _, _)| path)
}

fn local_art(root: &Path, names: &[&str]) -> Option<PathBuf> {
    names
        .iter()
        .map(|name| root.join(name))
        .find(|path| path.is_file())
}

fn hash_key(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))[..24].to_owned()
}

fn path_key(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_lowercase()
}

fn game(
    store: Store,
    identity: &str,
    name: String,
    root: PathBuf,
    launch: Launch,
    executable: Option<PathBuf>,
) -> Game {
    let art = local_art(
        &root,
        &["cover.png", "cover.jpg", "boxart.jpg", "poster.jpg"],
    );
    Game {
        id: format!("{}:{}", store.key(), identity),
        name,
        store,
        install_dir: root,
        launch,
        executable,
        art,
        working_dir: None,
        arguments: None,
        manifest_executable: false,
    }
}

fn exe_launch(exe: Option<&PathBuf>) -> Launch {
    exe.map_or(Launch::Unavailable, |p| Launch::Executable(p.clone()))
}

fn steam_locations() -> impl Iterator<Item = PathBuf> {
    let from_registry = [
        (
            HKEY_CURRENT_USER,
            r"Software\Valve\Steam",
            "SteamPath",
            REG_SAM_FLAGS(0),
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\Valve\Steam",
            "InstallPath",
            KEY_WOW64_32KEY,
        ),
    ]
    .into_iter()
    .filter_map(|(root, path, name, view)| {
        registry_text(root, path, name, view).map(PathBuf::from)
    });
    from_registry.chain(
        ["ProgramFiles(x86)", "ProgramFiles"]
            .into_iter()
            .filter_map(env_path)
            .map(|p| p.join("Steam")),
    )
}

fn steam_roots() -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    steam_locations()
        .filter(|root| root.join("steamapps").is_dir() && seen.insert(path_key(root)))
        .collect()
}

fn steam_libraries(root: &Path) -> BTreeSet<PathBuf> {
    let mut libraries = BTreeSet::from([root.to_path_buf()]);
    if let Some(vdf) = read_vdf(&root.join("steamapps").join("libraryfolders.vdf")) {
        if let Some(fields) = vdf.get("libraryfolders").and_then(Vdf::members) {
            libraries.extend(
                fields
                    .iter()
                    .filter(|(k, _)| k.parse::<u32>().is_ok())
                    .filter_map(|(_, v)| {
                        let path = PathBuf::from(v.string().or_else(|| v.get("path")?.string())?);
                        path.is_absolute().then_some(path)
                    }),
            );
        }
    }
    let mut seen = HashSet::new();
    libraries.retain(|library| seen.insert(path_key(library)));
    libraries
}

fn steam_cover(root: &Path, id: u32) -> Option<PathBuf> {
    let cache = root.join("appcache").join("librarycache");
    let files = |filenames: &[&str], old: &[&str]| {
        let folder = cache.join(id.to_string());
        local_art(&folder, filenames)
            .or_else(|| {
                directories(&folder)
                    .take(16)
                    .find_map(|sub| local_art(&sub, filenames))
            })
            .or_else(|| {
                old.iter()
                    .map(|suffix| cache.join(format!("{id}_{suffix}")))
                    .find(|path| path.is_file())
            })
    };
    files(
        &[
            "library_600x900.jpg",
            "library_capsule.jpg",
            "library_600x900_2x.jpg",
        ],
        &["library_600x900.jpg", "library_capsule.jpg"],
    )
}

// Formato local appinfo da Steam: https://github.com/xPaw/SteamAppInfo#appinfovdf
fn take<'a>(input: &mut &'a [u8], count: usize) -> Option<&'a [u8]> {
    let (value, rest) = input.split_at_checked(count)?;
    *input = rest;
    Some(value)
}

fn bin_u32(input: &mut &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(take(input, 4)?.try_into().ok()?))
}

fn bin_cstr<'a>(input: &mut &'a [u8]) -> Option<&'a [u8]> {
    let end = input.iter().position(|&b| b == 0)?;
    Some(&take(input, end + 1)?[..end])
}

fn bin_app_type(mut input: &[u8], keys: Option<&[&[u8]]>) -> Option<String> {
    // Lê apenas common/type; os outros valores são saltados sem montar uma árvore.
    let (mut depth, mut common) = (0, None);
    while let Some((&kind, rest)) = input.split_first() {
        input = rest;
        if matches!(kind, 8 | 11) {
            if common == Some(depth) || depth == 0 {
                return None;
            }
            depth -= 1;
            continue;
        }
        let key = if let Some(keys) = keys {
            *keys.get(bin_u32(&mut input)? as usize)?
        } else {
            bin_cstr(&mut input)?
        };
        match kind {
            0 => {
                depth += 1;
                if depth > 64 {
                    return None;
                }
                if depth <= 2 && key.eq_ignore_ascii_case(b"common") {
                    common = Some(depth);
                }
            }
            1 => {
                let value = bin_cstr(&mut input)?;
                if common == Some(depth) && key.eq_ignore_ascii_case(b"type") {
                    return Some(std::str::from_utf8(value).ok()?.to_ascii_lowercase());
                }
            }
            2 | 3 | 4 | 6 => {
                take(&mut input, 4)?;
            }
            7 | 10 => {
                take(&mut input, 8)?;
            }
            _ => return None,
        }
    }
    None
}

fn read_steam_types(
    data: &[u8],
    wanted: &HashSet<u32>,
    out: &mut HashMap<u32, String>,
) -> Option<()> {
    let mut input = data;
    let magic = bin_u32(&mut input)?;
    take(&mut input, 4)?; // universe
    let key_storage;
    let keys = match magic {
        0x07564427 | 0x07564428 => None,
        0x07564429 => {
            let offset =
                usize::try_from(u64::from_le_bytes(take(&mut input, 8)?.try_into().ok()?)).ok()?;
            let mut table = data.get(offset..)?;
            let count = bin_u32(&mut table)? as usize;
            if count > 500_000 || offset < 16 {
                return None;
            }
            key_storage = (0..count)
                .map(|_| bin_cstr(&mut table))
                .collect::<Option<Vec<_>>>()?;
            input = data.get(16..offset)?;
            Some(key_storage.as_slice())
        }
        _ => return None,
    };
    let header = if magic == 0x07564427 { 40 } else { 60 };
    loop {
        let id = bin_u32(&mut input)?;
        if id == 0 {
            return Some(());
        }
        let size = bin_u32(&mut input)? as usize;
        let record = take(&mut input, size)?;
        if wanted.contains(&id) {
            if let Some(kind) = record
                .get(header..)
                .and_then(|record| bin_app_type(record, keys))
            {
                out.insert(id, kind);
            }
        }
    }
}

fn steam_shard(mut id: u32) -> u8 {
    id ^= id >> 16;
    id = id.wrapping_mul(0x85eb_ca6b);
    id ^= id >> 13;
    id = id.wrapping_mul(0xc2b2_ae35);
    (id ^ (id >> 16)) as u8
}

fn read_shard_types(
    mut data: &[u8],
    wanted: &HashSet<u32>,
    out: &mut HashMap<u32, String>,
) -> Option<()> {
    if bin_u32(&mut data)? != 0x0756442a {
        return None;
    }
    take(&mut data, 12)?; // universe, shard, shard count
    let apps = bin_u32(&mut data)?;
    let size = bin_u32(&mut data)? as usize;
    let mut index = {
        take(&mut data, 20)?;
        take(&mut data, size)?
    };
    for _ in 0..apps {
        let id = bin_u32(&mut index)?;
        take(&mut index, 8)?; // offset and size in the payload
        let summary_size = bin_u32(&mut index)? as usize;
        let mut summary = take(&mut index, summary_size)?;
        if !wanted.contains(&id) {
            continue;
        }
        take(&mut summary, 37)?; // timestamps, token, prerelease flag, SHA-1
        let flags = bin_u32(&mut summary)?;
        let kind = match flags {
            value if value & 1 != 0 => "game",
            value if value & 8 != 0 => "demo",
            value if value & 0xc000_7ff6 != 0 => "other",
            _ => continue,
        };
        out.insert(id, kind.to_owned());
    }
    Some(())
}

fn steam_types(root: &Path, wanted: &HashSet<u32>) -> HashMap<u32, String> {
    let mut types = HashMap::new();
    if wanted.is_empty() {
        return types;
    }
    let cache = root.join("appcache");
    if let Some(data) = read_limited(&cache.join("appinfo.vdf"), 128 * 1024 * 1024) {
        let _ = read_steam_types(&data, wanted, &mut types);
    }
    let shards: HashSet<_> = wanted.iter().map(|&id| steam_shard(id)).collect();
    let directory = cache.join("appinfo");
    for shard in shards {
        if let Some(data) = read_limited(
            &directory.join(format!("appinfo_{shard:02x}.vdf")),
            16 * 1024 * 1024,
        ) {
            let _ = read_shard_types(&data, wanted, &mut types);
        }
    }
    types
}

fn non_game_steam_type(kind: &str) -> bool {
    [
        "application",
        "tool",
        "dlc",
        "config",
        "driver",
        "video",
        "hardware",
        "music",
        "advertising",
        "guide",
        "series",
        "other",
    ]
    .iter()
    .any(|known| kind.eq_ignore_ascii_case(known))
}

fn steam_games(root: &Path) -> Vec<Game> {
    let mut manifests = Vec::new();
    for library in steam_libraries(root) {
        let steamapps = library.join("steamapps");
        for entry in entries(&steamapps).take(12_000) {
            let path = entry.path();
            if !has_ext(&path, "acf") || !folder_name(&path).starts_with("appmanifest_") {
                continue;
            }
            let Some(vdf) = read_vdf(&path) else { continue };
            let Some(state) = vdf.get("AppState") else {
                continue;
            };
            let field = |key| state.get(key)?.string();
            let (Some(id), Some(name), Some(directory)) = (
                field("appid").and_then(|id| id.parse::<u32>().ok()),
                field("name"),
                field("installdir").and_then(|name| child_path(&steamapps.join("common"), name)),
            ) else {
                continue;
            };
            if !directory.is_dir()
                || field("AppType")
                    .or_else(|| field("type"))
                    .is_some_and(non_game_steam_type)
            {
                continue;
            }
            manifests.push((id, name.to_owned(), directory));
        }
    }
    let types = steam_types(root, &manifests.iter().map(|(id, _, _)| *id).collect());
    manifests
        .into_iter()
        .filter_map(|(id, name, directory)| {
            if let Some(kind) = types.get(&id) {
                if non_game_steam_type(kind) {
                    return None;
                }
            } else if client_or_tool(&name) {
                return None;
            }
            let executable = executable_in(&directory, &name);
            let mut game = game(
                Store::Steam,
                &id.to_string(),
                name,
                directory,
                Launch::Uri(format!("steam://rungameid/{id}")),
                executable,
            );
            game.art = steam_cover(root, id).or(game.art);
            Some(game)
        })
        .collect()
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

fn epic_manifest_dir(program_data: &Path) -> PathBuf {
    program_data.join(r"Epic\EpicGamesLauncher\Data\Manifests")
}

fn watch_manifest_paths(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut watched = HashSet::new();
    let mut dirs = Vec::new();
    for path in paths {
        // Watch the parent as well so deletion and recreation change the watched set.
        // Before installation, the nearest existing parent observes directory creation.
        let parent = path.ancestors().skip(1).find(|parent| parent.is_dir());
        for dir in [path.is_dir().then_some(path.as_path()), parent]
            .into_iter()
            .flatten()
        {
            if watched.insert(path_key(dir)) {
                dirs.push(dir.to_path_buf());
            }
        }
    }
    dirs.sort_unstable();
    dirs
}

pub(crate) fn manifest_watch_dirs() -> Vec<PathBuf> {
    let libraries = steam_roots()
        .iter()
        .flat_map(|root| steam_libraries(root))
        .collect::<Vec<_>>();
    let steam = steam_locations()
        .chain(libraries)
        .map(|path| path.join("steamapps"));
    let epic = env_path("ProgramData").map(|path| epic_manifest_dir(&path));
    watch_manifest_paths(steam.chain(epic))
}

fn epic_games(program_data: &Path) -> Vec<Game> {
    entries(&epic_manifest_dir(program_data))
        .take(8_000)
        .filter_map(|entry| {
            let path = entry.path();
            if !has_ext(&path, "item") {
                return None;
            }
            let manifest: Value = json_file(&path)?;
            let value = |key| {
                manifest
                    .get(key)
                    .and_then(Value::as_str)
                    .filter(|text| !text.trim().is_empty())
            };
            let directory = PathBuf::from(value("InstallLocation")?);
            let app = value("AppName")?;
            let name = value("DisplayName").unwrap_or(app);
            if !directory.is_dir()
                || name.starts_with("Unreal Engine")
                || manifest
                    .get("bIsIncompleteInstall")
                    .and_then(Value::as_bool)
                    == Some(true)
                || manifest.get("bIsDLC").and_then(Value::as_bool) == Some(true)
                || manifest.get("bIsApplication").and_then(Value::as_bool) == Some(false)
            {
                return None;
            }
            let manifest_executable = value("LaunchExecutable").and_then(|exe| inside_file(&directory, exe));
            let exact = manifest_executable.is_some();
            let executable = manifest_executable.or_else(|| executable_in(&directory, name));
            let namespace = value("CatalogNamespace");
            let item = value("CatalogItemId");
            let launch = match (namespace, item) {
                (Some(ns), Some(item)) => Launch::Uri(format!(
                    "com.epicgames.launcher://apps/{}%3A{}%3A{}?action=launch&silent=true",
                    comum::rede::url_encode(ns),
                    comum::rede::url_encode(item),
                    comum::rede::url_encode(app)
                )),
                _ => exe_launch(executable.as_ref()),
            };
            let key = hash_key(&format!("{}:{app}", namespace.unwrap_or("")));
            let mut found = game(
                Store::Epic,
                &key,
                name.to_owned(),
                directory,
                launch,
                executable,
            );
            found.manifest_executable = exact;
            found.arguments = value("LaunchCommand").map(str::to_owned);
            Some(found)
        })
        .collect()
}

fn registry_games(store: Store, subkey: &str) -> Vec<Game> {
    let mut out = Vec::new();
    for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
        let Some(base) = RegistryKey::open(HKEY_LOCAL_MACHINE, subkey, view) else {
            continue;
        };
        for id in base.subkeys() {
            let Some(entry) = RegistryKey::open(base.0, &id, view) else {
                continue;
            };
            if store == Store::Gog
                && entry
                    .text("dependsOn")
                    .is_some_and(|id| id.trim() != "0" && !id.trim().is_empty())
            {
                continue;
            }
            let Some(directory) = entry
                .text(if store == Store::Gog {
                    "path"
                } else {
                    "InstallDir"
                })
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
            else {
                continue;
            };
            let name = entry
                .text("gameName")
                .or_else(|| entry.text("DisplayName"))
                .unwrap_or_else(|| folder_name(&directory));
            let manifest_executable = entry.text("exe").and_then(|exe| inside_file(&directory, &exe));
            let exact = manifest_executable.is_some();
            let executable = manifest_executable.or_else(|| executable_in(&directory, &name));
            let launch = if store == Store::Ubisoft && id.bytes().all(|b| b.is_ascii_digit()) {
                Launch::Uri(format!("uplay://launch/{id}/0"))
            } else {
                exe_launch(executable.as_ref())
            };
            let mut found = game(store, &hash_key(&id), name, directory, launch, executable);
            found.manifest_executable = exact;
            if store == Store::Gog {
                found.working_dir = entry
                    .text("workingDir")
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute() && path.is_dir());
                found.arguments = entry.text("launchParam");
            }
            out.push(found);
        }
    }
    out
}

fn shelf_store(name: &str) -> Option<Store> {
    Some(match name.to_lowercase().as_str() {
        "xbox" | "xboxgames" | "xbox games" => Store::Xbox,
        "ea" | "ea games" | "origin games" => Store::Ea,
        "gog games" | "gog galaxy" | "gog" => Store::Gog,
        "epic games" | "epic" => Store::Epic,
        "ubisoft games" | "ubisoft" | "uplay" => Store::Ubisoft,
        "games" | "jeux" | "rockstar" | "rockstar games" | "amazon games" | "battle.net"
        | "hoyoplay" | "rls" | "sw2" => Store::Local,
        _ => return None,
    })
}

fn folder_game(directory: &Path, store: Store) -> Option<Game> {
    let name = folder_name(directory);
    if client_or_tool(&name) {
        return None;
    }
    let key = hash_key(&path_key(directory));
    let executable = executable_in(directory, &name)?;
    Some(game(
        store,
        &key,
        name,
        directory.to_path_buf(),
        Launch::Executable(executable.clone()),
        Some(executable),
    ))
}

fn auxiliary_directory(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "bin",
        "bin32",
        "bin64",
        "binaries",
        "win32",
        "win64",
        "x86",
        "x64",
        "engine",
        "redist",
        "_commonredist",
        "redistributables",
        "support",
        "tools",
        "launcher",
        "data",
        "game",
        "content",
        "plugins",
        "directx",
        "vcredist",
        "__installer",
    ]
    .contains(&n.as_str())
        || (shelf_store(name).is_none() && client_or_tool(name))
}

fn scan_shelf(path: &Path, store: Store, depth: u8, budget: &mut usize, out: &mut Vec<Game>) {
    if depth > 3 || *budget == 0 {
        return;
    }
    *budget -= 1;
    let own_shelf = shelf_store(&folder_name(path));
    let store = own_shelf.filter(|_| store == Store::Local).unwrap_or(store);
    let children: Vec<_> = directories(path)
        .take(1_000)
        .filter(|child| !auxiliary_directory(&folder_name(child)))
        .collect();
    for entry in children {
        if *budget == 0 {
            break;
        }
        let name = folder_name(&entry);
        if shelf_store(&name).is_some() {
            scan_shelf(&entry, store, depth + 1, budget, out);
        } else if let Some(detected) = folder_game(&entry, store) {
            *budget -= 1;
            out.push(detected);
        } else {
            scan_shelf(&entry, store, depth + 1, budget, out);
        }
    }
}

fn shelf(path: &Path, store: Store, out: &mut Vec<Game>) {
    if shelf_store(&folder_name(path)).is_some() || !client_or_tool(&folder_name(path)) {
        scan_shelf(path, store, 0, &mut 2_500, out);
    }
}

fn common_shelves() -> Vec<PathBuf> {
    let dirs = ["ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(env_path)
        .flat_map(|root| {
            [
                "EA Games",
                "Origin Games",
                "GOG Games",
                "Epic Games",
                "Ubisoft Games",
                "Rockstar Games",
            ]
            .map(|folder| root.join(folder))
        });
    let drives = unsafe { GetLogicalDrives() };
    let fixed = (0..26)
        .filter(move |&i| drives & (1 << i) != 0)
        .filter_map(|i| {
            let path = format!("{}:\\", (b'A' + i as u8) as char);
            let w = comum::wz(&path);
            (unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) } == 3).then_some(PathBuf::from(path))
        });
    let mut seen = HashSet::new();
    dirs.chain(fixed.flat_map(|root| {
        [
            "XboxGames",
            "Games",
            "Jeux",
            "EA Games",
            "GOG Games",
            "Epic Games",
            "Ubisoft Games",
        ]
        .map(|folder| root.join(folder))
    }))
    .filter(|root| root.is_dir() && seen.insert(path_key(root)))
    .collect()
}

pub(crate) fn raiz_jogo_local(game: &Game, exe: &Path, verificar: bool) -> bool {
    let root = &game.install_dir;
    if game.store != Store::Local
        || game.direct_executable().is_none_or(|p| path_key(p) != path_key(exe))
        || shelf_store(&folder_name(root)).is_some()
        || !root.parent().is_some_and(|parent| {
            common_shelves().iter().any(|shelf| {
                parent.ancestors().any(|ancestor| path_key(ancestor) == path_key(shelf))
            })
        })
    {
        return false;
    }
    !verificar || folder_game(root, Store::Local).is_some_and(|found| {
        found.id == game.id && found.executable.is_some_and(|p| path_key(&p) == path_key(exe))
    })
}

pub fn scan_installed() -> Vec<Game> {
    let mut out = Vec::new();
    for root in steam_roots() {
        out.extend(steam_games(&root));
    }
    if let Some(program_data) = env_path("ProgramData") {
        out.extend(epic_games(&program_data));
    }
    out.extend(registry_games(Store::Gog, r"SOFTWARE\GOG.com\Games"));
    out.extend(registry_games(
        Store::Ubisoft,
        r"SOFTWARE\Ubisoft\Launcher\Installs",
    ));
    let store_entries = out.len();
    for path in common_shelves() {
        shelf(&path, Store::Local, &mut out);
    }
    retain_distinct(&mut out, store_entries);
    finish_scan(&mut out);
    out
}

pub fn scan_indexed(paths: impl IntoIterator<Item = PathBuf>, installed: &[Game]) -> Vec<Game> {
    let mut out = indexed::discover_games(paths, installed);
    finish_scan(&mut out);
    out
}

fn finish_scan(out: &mut [Game]) {
    for game in out.iter_mut() {
        if game.art.is_none() {
            game.art = cached_cover(game);
        }
    }
    out.sort_by_cached_key(|game| game.name.to_lowercase());
}

fn retain_distinct(games: &mut Vec<Game>, store_entries: usize) {
    let (mut ids, mut folders, mut titled_folders, mut executables) = (
        HashSet::new(),
        HashSet::new(),
        HashSet::new(),
        HashSet::new(),
    );
    let mut index = 0;
    games.retain(|game| {
        let store_entry = index < store_entries;
        index += 1;
        let folder = path_key(&game.install_dir);
        let exe = game.executable.as_deref().map(path_key);
        let title = (folder.clone(), normalized_title(&game.name));
        if ids.contains(&game.id)
            || titled_folders.contains(&title)
            || (!store_entry
                && (folders.contains(&folder)
                    || exe.as_ref().is_some_and(|path| executables.contains(path))))
        {
            return false;
        }
        ids.insert(game.id.clone());
        folders.insert(folder);
        titled_folders.insert(title);
        executables.extend(exe);
        true
    });
}

fn normalized_title(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn steam_language() -> &'static str {
    match comum::idioma::code() {
        "fr" => "french",
        "pt" => "brazilian",
        "de" => "german",
        "es" => "spanish",
        "it" => "italian",
        "ja" => "japanese",
        "ko" => "koreana",
        "pl" => "polish",
        "ru" => "russian",
        "tr" => "turkish",
        "vi" => "vietnamese",
        "zh" | "zh-Hans" => "schinese",
        _ => "english",
    }
}

fn cached_cover(game: &Game) -> Option<PathBuf> {
    let directory = shell_data("games-metadata")?.join(hash_key(&game.id));
    let meta: Metadata =
        json_file(&directory.join(format!("{}.json", steam_language()))).unwrap_or_default();
    meta.art
        .filter(|p| p.starts_with(&directory) && p.is_file())
        .or_else(|| local_art(&directory, &["cover.jpg", "cover.png", "cover.webp"]))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tree(PathBuf);
    impl Tree {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "wacos-games-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn path(&self, path: &str) -> PathBuf {
            self.0.join(path)
        }

        fn write(&self, path: &str, data: impl AsRef<[u8]>) {
            let path = self.path(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap();
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn steam_keeps_installed_demos_and_reads_app_types_from_the_local_cache() {
        let tree = Tree::new();
        let extra = tree.path("extra").to_string_lossy().replace('\\', r"\\");
        tree.write(
            "steam/steamapps/libraryfolders.vdf",
            format!(r#""libraryfolders" {{ "1" {{ "path" "{extra}" }} }}"#),
        );
        for (id, name, library) in [
            (620, "Portal 2", "extra"),
            (98, "Demo", "steam"),
            (120, "Desktop Utility", "steam"),
        ] {
            tree.write(
                &format!("{library}/steamapps/appmanifest_{id}.acf"),
                format!(r#""AppState" {{ "appid" "{id}" "name" "{name}" "installdir" "{name}" }}"#),
            );
            tree.write(&format!("{library}/steamapps/common/{name}/Game.exe"), []);
        }
        let mut bytes = vec![0x29, 0x44, 0x56, 7, 1, 0, 0, 0];
        bytes.extend([0; 8]);
        for (id, kind) in [(98u32, "demo"), (120, "application")] {
            let mut record = vec![0; 60];
            record.extend([0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 2, 0, 0, 0]);
            record.extend(kind.bytes());
            record.extend([0, 8, 8, 8]);
            bytes.extend(id.to_le_bytes());
            bytes.extend((record.len() as u32).to_le_bytes());
            bytes.extend(record);
        }
        bytes.extend([0; 4]);
        let table_offset = bytes.len() as u64;
        bytes[8..16].copy_from_slice(&table_offset.to_le_bytes());
        bytes.extend(b"\x03\x00\x00\x00appinfo\0common\0type\0");
        tree.write("steam/appcache/appinfo.vdf", bytes);
        let games = steam_games(&tree.path("steam"));
        assert_eq!(games.len(), 2);
        assert!(games.iter().any(|g| g.id == "steam:98"));
        assert!(games.iter().any(|g| g.id == "steam:620"
            && matches!(&g.launch, Launch::Uri(uri) if uri == "steam://rungameid/620")));
    }

    #[test]
    fn steam_shard_recognizes_known_non_games_without_rejecting_future_types() {
        let mut index = Vec::new();
        for (id, flags) in [(1u32, 4u32), (2, 8), (3, 0x10000)] {
            index.extend(id.to_le_bytes());
            index.extend([0; 8]);
            index.extend(41u32.to_le_bytes());
            index.extend([0; 37]);
            index.extend(flags.to_le_bytes());
        }
        let mut data = 0x0756442au32.to_le_bytes().to_vec();
        data.extend([0; 12]);
        data.extend(3u32.to_le_bytes());
        data.extend((index.len() as u32).to_le_bytes());
        data.extend([0; 20]);
        data.extend(index);
        let mut kinds = HashMap::new();
        read_shard_types(&data, &HashSet::from([1, 2, 3]), &mut kinds).unwrap();
        assert_eq!(
            kinds,
            HashMap::from([(1, "other".into()), (2, "demo".into())])
        );
    }

    #[test]
    fn epic_manifest_excludes_partial_installs_and_keeps_the_store_launch_uri() {
        let tree = Tree::new();
        tree.write("Installed/Game.exe", []);
        let manifest = serde_json::json!({
            "DisplayName": "Game", "AppName": "game", "InstallLocation": tree.path("Installed"),
            "CatalogNamespace": "namespace", "CatalogItemId": "item", "LaunchExecutable": "Game.exe",
        });
        let base = "Epic/EpicGamesLauncher/Data/Manifests";
        tree.write(&format!("{base}/game.item"), manifest.to_string());
        let mut partial = manifest;
        partial["bIsIncompleteInstall"] = Value::Bool(true);
        tree.write(&format!("{base}/partial.item"), partial.to_string());
        let games = epic_games(&tree.path(""));
        assert_eq!(games.len(), 1);
        assert_eq!(
            games[0].executable.as_ref(),
            Some(&tree.path("Installed/Game.exe"))
        );
        assert!(
            matches!(&games[0].launch, Launch::Uri(uri) if uri.contains("namespace%3Aitem%3Agame"))
        );
    }

    #[test]
    fn manifest_watches_follow_directory_creation_and_include_existing_parents() {
        let tree = Tree::new();
        let epic = epic_manifest_dir(&tree.0);
        assert_eq!(watch_manifest_paths([epic.clone()]), [tree.0.clone()]);
        tree.write("Epic/EpicGamesLauncher/Data/anything", []);
        let data = epic.parent().unwrap().to_path_buf();
        assert_eq!(watch_manifest_paths([epic.clone()]), [data.clone()]);
        tree.write("Epic/EpicGamesLauncher/Data/Manifests/game.item", []);
        assert_eq!(watch_manifest_paths([epic.clone()]), [data, epic]);
    }

    #[test]
    fn nested_shelves_separate_playable_games_from_clients_and_helpers() {
        let tree = Tree::new();
        for file in [
            "Games/RLS/GTA V Enhanced/GTA5_Enhanced.exe",
            "Games/RLS/GTA V Enhanced/GTA5_Enhanced_BE.exe",
            "Games/FL27/FL_2027.exe",
            "Games/FL27/FL 2027 start.exe",
            "Games/FL27/FL27 Switcher.exe",
            "Games/FL27/Settings.exe",
            "Games/EA/Example/bin/x64/Example.exe",
            "Games/HoYoPlay/HoYoPlay.exe",
            "Games/HoYoPlay/games/ZenlessZoneZero Game/ZenlessZoneZero.exe",
            "Games/MO2/ModOrganizer.exe",
            "Games/TegraRCMGui/TegraRCMGui.exe",
            "Games/Ryujinx/Ryujinx.exe",
            "Games/CDUMM/CDUMM3.exe",
            "Games/Tool Collection/CrimsonSaveEditorStandalone.exe",
            "Games/Rockstar Games/Social Club/SocialClubHelper.exe",
        ] {
            tree.write(file, []);
        }
        let mut games = Vec::new();
        shelf(&tree.path("Games"), Store::Local, &mut games);
        let filenames: HashSet<_> = games
            .iter()
            .filter_map(|game| game.executable.as_ref()?.file_name()?.to_str())
            .collect();
        assert_eq!(
            filenames,
            HashSet::from([
                "GTA5_Enhanced.exe",
                "FL_2027.exe",
                "Example.exe",
                "ZenlessZoneZero.exe"
            ])
        );
    }

    #[test]
    fn indexed_games_recognize_packaged_builds_outside_known_shelves() {
        let tree = Tree::new();
        let files = [
            "Vault/Studio/My Adventure/My Adventure.exe",
            "Vault/Studio/My Adventure/My Adventure_Data/globalgamemanagers",
            "Vault/Studio/My Adventure/UnityCrashHandler64.exe",
            "Volume/Deep/Unusual/Forest.exe",
            "Volume/Deep/Unusual/Forest/Content/Paks/Forest-Windows.utoc",
            "Volume/Deep/Unusual/Forest/Binaries/Win64/Forest-Win64-Shipping.exe",
            "Anywhere/Another Directory/Starlight.exe",
            "Anywhere/Another Directory/Starlight.pck",
        ];
        let paths = files
            .into_iter()
            .map(|file| {
                tree.write(file, []);
                tree.path(file)
            })
            .collect::<Vec<_>>();
        let games = scan_indexed(paths.into_iter().rev(), &[]);
        assert_eq!(
            games.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
            ["Forest", "My Adventure", "Starlight"]
        );
        assert_eq!(
            games[0].executable.as_ref(),
            Some(&tree.path("Volume/Deep/Unusual/Forest.exe"))
        );
    }

    #[test]
    fn indexed_discovery_skips_tools_source_projects_and_known_installations() {
        let tree = Tree::new();
        let files = [
            "Apps/Desktop App/Desktop App.exe",
            "Apps/Desktop App/resources/app.pak",
            "Apps/Render Editor/Render Editor.exe",
            "Apps/Render Editor/Render Editor_Data/globalgamemanagers",
            "Dev/Godot/game.exe",
            "Dev/Godot/game.pck",
            "Dev/Godot/project.godot",
            "Dev/Unity/ProjectSettings/ProjectVersion.txt",
            "Dev/Unity/Build/Play.exe",
            "Dev/Unity/Build/Play_Data/globalgamemanagers",
            "Backup/Arcade/Arcade.exe",
            "Backup/Arcade/Arcade.pck",
            "Steam/steamapps/common/Tool/Tool.exe",
            "Steam/steamapps/common/Tool/Tool.pck",
            "Library/Owned/Owned.exe",
            "Library/Owned/bin/Owned.exe",
            "Library/Owned/bin/Owned.pck",
        ];
        let paths = files
            .into_iter()
            .map(|file| {
                tree.write(file, []);
                let path = tree.path(file);
                assert!(indexed_candidate_name(path.file_name().unwrap()));
                path
            })
            .collect::<Vec<_>>();
        let installed = folder_game(&tree.path("Library/Owned"), Store::Gog).unwrap();
        assert!(scan_indexed(paths, &[installed]).is_empty());
        assert!(!indexed_candidate_name(OsStr::new("desktop.ini")));
    }

    #[test]
    fn detected_oculus_game_uses_its_installed_launcher() {
        let tree = Tree::new();
        let install = "Oculus/Software/example-game";
        let files = [
            format!("{install}/Adventure.exe"),
            format!("{install}/Adventure_Data/globalgamemanagers"),
            format!("{install}/launch.exe"),
        ];
        let paths = files
            .iter()
            .map(|file| {
                tree.write(file, []);
                tree.path(file)
            })
            .collect::<Vec<_>>();
        let manifest = "Oculus/Manifests/example-game.json";
        tree.write(
            manifest,
            r#"{
            "packageType":"APP", "canonicalName":"example-game",
            "launchFile":"launch.exe", "launchParameters":"--vr"
        }"#,
        );
        let games = scan_indexed(paths.clone(), &[]);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].executable, Some(tree.path(&files[2])));
        assert_eq!(games[0].arguments.as_deref(), Some("--vr"));

        tree.write("Oculus/Software/other.exe", []);
        tree.write(
            manifest,
            r#"{
            "packageType":"APP", "canonicalName":"example-game",
            "launchFile":"../other.exe"
        }"#,
        );
        let games = scan_indexed(paths, &[]);
        assert_eq!(games[0].executable, Some(tree.path(&files[0])));
    }

    #[test]
    fn collisions_preserve_store_launches_and_distinct_titles_sharing_an_exe() {
        let tree = Tree::new();
        tree.write("Install/Game.exe", []);
        let directory = tree.path("Install");
        let exe = tree.path("Install/Game.exe");
        let one = game(
            Store::Steam,
            "1",
            "First".into(),
            directory.clone(),
            Launch::Uri("steam://rungameid/1".into()),
            Some(exe.clone()),
        );
        let two = game(
            Store::Steam,
            "2",
            "Second".into(),
            directory.clone(),
            Launch::Uri("steam://rungameid/2".into()),
            Some(exe),
        );
        let duplicate = folder_game(&directory, Store::Local).unwrap();
        let mut games = vec![one, two, duplicate];
        retain_distinct(&mut games, 2);
        assert_eq!(
            games.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            ["steam:1", "steam:2"]
        );
    }

    #[test]
    fn uri_elevation_requires_an_identified_executable_inside_the_game() {
        let tree = Tree::new();
        tree.write("Game/bin/Example.exe", []);
        tree.write("Game/bin/Tool.exe", []);
        tree.write("Game/bin/Updater.exe", []);
        tree.write("Other/Example.exe", []);
        let mut game = game(
            Store::Steam,
            "1",
            "Example".into(),
            tree.path("Game"),
            Launch::Uri("steam://rungameid/1".into()),
            Some(tree.path("Game/bin/Example.exe")),
        );
        game.arguments = Some(r#"--profile="Project files""#.into());
        game.working_dir = Some(tree.path("Game"));
        assert_eq!(
            game.executable_command(),
            Some((
                tree.path("Game/bin/Example.exe").as_path(),
                r#"--profile="Project files""#,
                tree.path("Game").as_path(),
            ))
        );
        game.executable = None;
        assert!(game.executable_command().is_none());
        game.executable = Some(tree.path("Other/Example.exe"));
        assert!(game.executable_command().is_none());
        game.executable = Some(tree.path("Game/bin/Tool.exe"));
        assert!(game.executable_command().is_none());
        game.manifest_executable = true;
        assert!(game.executable_command().is_some());
        game.executable = Some(tree.path("Game/bin/Updater.exe"));
        assert!(game.executable_command().is_none());
    }

    #[test]
    fn generic_exe_launch_is_only_used_when_path_preserves_the_original_command() {
        let tree = Tree::new();
        tree.write("Game/bin/Game.exe", []);
        let mut game = folder_game(&tree.path("Game"), Store::Local).unwrap();
        assert_eq!(
            game.direct_executable(),
            Some(tree.path("Game/bin/Game.exe").as_path())
        );
        game.working_dir = Some(tree.path("Game"));
        assert!(game.direct_executable().is_none());
        game.working_dir = Some(tree.path("Game/bin"));
        game.arguments = Some("--start offline".into());
        assert!(game.direct_executable().is_none());
    }
}
