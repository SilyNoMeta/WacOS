//! indice.cpp: o índice de arquivos próprio do Shell (para o Spotlight): nomes, pastas e datas de tudo na pasta do
//! usuário (sem a AppData) e nos outros discos fixos (sem as pastas do sistema), em memória e salvo em
//! %APPDATA%\Shell\indice.db (mesmo formato do C++: 'INDX' v2, nós de 24 bytes e os nomes em UTF-16). Ao abrir, o
//! arquivo salvo é lido (busca pronta na hora) e uma varredura nova roda em segundo plano (pulada se o Shell só
//! reiniciou: indice.db.vivo); depois o vigia das pastas relê só as que mudaram. A busca é uma passada na memória.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use comum::windows::core::*;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Storage::FileSystem::*;
use comum::windows::Win32::System::IO::{CancelIo, GetOverlappedResult, OVERLAPPED};
use comum::windows::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount, GetTickCount64};
use comum::windows::Win32::System::Threading::*;
use comum::windows::Win32::UI::Shell::*;
use comum::*;

use crate::{game_library::{indexed_candidate_name, manifest_watch_dirs}, jogo, launchpad::game_catalog, log};

const ROOT: u32 = u32::MAX;
const LOCAL: u32 = 0x8000_0000;
const MAGIC: u32 = 0x5844_4E49; // 'INDX'
const VERSION: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Node {
    /// índice do pai (ROOT = raiz: o nome é o caminho inteiro)
    parent: u32,
    /// posição em names
    name: u32,
    len: u16,
    dir: u16,
    /// FILETIME
    mtime: u64,
}
#[derive(Default)]
struct Index {
    nodes: Vec<Node>,
    /// todos os nomes, um atrás do outro
    names: Vec<u16>,
}
pub struct Hit {
    pub path: String,
    pub name: String,
    pub dir: bool,
    pub score: i32,
}

static IDX: RwLock<Index> = RwLock::new(Index { nodes: Vec::new(), names: Vec::new() });
static READY: AtomicBool = AtomicBool::new(false);
static DEAD: AtomicU64 = AtomicU64::new(0);
static ULTIMA_COMPLETA: AtomicU64 = AtomicU64::new(0);
static FILE: OnceLock<String> = OnceLock::new();
static INSTALLED_CHANGED: AtomicBool = AtomicBool::new(false);
const PREFIX_CACHE_SIZE: usize = 6;
const PREFIX_CANDIDATE_LIMIT: usize = 180_000;
struct Prefix {
    query: Vec<u16>,
    ids: Arc<[u32]>,
}
static PREFIXES: Mutex<VecDeque<Prefix>> = Mutex::new(VecDeque::new());

fn clear_prefixes() {
    PREFIXES.lock().unwrap().clear();
}

fn replace_index(ix: Index) {
    let mut previous = IDX.write().unwrap();
    *previous = ix;
    clear_prefixes();
}

fn file() -> &'static str {
    FILE.get().map(|s| s.as_str()).unwrap_or("")
}
fn agora_ft() -> u64 {
    let f = unsafe { GetSystemTimeAsFileTime() };
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}
/// tabela caractere → minúscula sem acento (a busca compara por ela, sem guardar uma cópia dos nomes)
fn fold_table() -> &'static [u16] {
    static T: OnceLock<Vec<u16>> = OnceLock::new();
    T.get_or_init(|| {
        let from: Vec<char> = "áàâãäéèêëíìîïóòôõöúùûüçñ".chars().collect();
        let to: Vec<char> = "aaaaaeeeeiiiiooooouuuucn".chars().collect();
        (0..=0xFFFFu32)
            .map(|i| {
                let Some(c) = char::from_u32(i) else { return i as u16 };
                let l = c.to_lowercase().next().unwrap_or(c);
                let l = from.iter().position(|&f| f == l).map(|k| to[k]).unwrap_or(l);
                if (l as u32) <= 0xFFFF {
                    l as u16
                } else {
                    i as u16
                }
            })
            .collect()
    })
}
fn lower(s: &str) -> String {
    s.to_lowercase()
}
fn skip_dir(n: &str, top: bool, profile: bool) -> bool {
    if n.starts_with('.') {
        return true; // .git, .cache, .vscode...
    }
    let eq = |l: &[&str]| l.iter().any(|s| n.eq_ignore_ascii_case(s));
    if eq(&["node_modules", "__pycache__", "$Recycle.Bin", "System Volume Information", "$WinREAgent", "$SysReset", "Config.Msi", "Recovery"]) {
        return true;
    }
    if top && !profile && eq(&["Windows", "Program Files", "Program Files (x86)", "ProgramData", "PerfLogs", "Users", "MSOCache", "Intel", "AMD", "Windows.old", "$WINDOWS.~BT", "$Windows.~WS", "$GetCurrent", "OneDriveTemp", "inetpub", "XboxGames"]) {
        return true;
    }
    top && profile && eq(&["AppData", "MicrosoftEdgeBackups"])
}
fn known(id: &GUID) -> String {
    unsafe {
        match SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) {
            Ok(p) => {
                let s = from_w(p.as_wide());
                comum::windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
                s
            }
            Err(_) => String::new(),
        }
    }
}
/// raízes: a pasta do usuário e todos os discos fixos; no disco do Windows ficam de fora as pastas do sistema e a Users
fn roots() -> Vec<(String, bool)> {
    let mut r = Vec::new();
    let prof = known(&FOLDERID_Profile);
    if !prof.is_empty() {
        r.push((prof, true));
    }
    let mask = unsafe { GetLogicalDrives() };
    for d in 0..26u32 {
        if mask & (1 << d) == 0 {
            continue;
        }
        let root = format!("{}:\\", (b'A' + d as u8) as char);
        if unsafe { GetDriveTypeW(pc(&wz(&root))) } == 3 {
            // DRIVE_FIXED
            r.push((root[..2].to_string(), false));
        }
    }
    r
}
fn ft(f: &FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}
fn local_volumes() -> Vec<(PathBuf, u32)> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|&d| mask & (1 << d) != 0)
        .filter_map(|d| {
            let root = format!("{}:\\", (b'A' + d as u8) as char);
            let wide = wz(&root);
            if !matches!(unsafe { GetDriveTypeW(pc(&wide)) }, 2 | 3) {
                return None; // DRIVE_REMOVABLE or DRIVE_FIXED
            }
            let mut serial = 0;
            unsafe { GetVolumeInformationW(pc(&wide), None, Some(&mut serial), None, None, None) }.ok()?;
            Some((PathBuf::from(root), serial))
        })
        .collect()
}

fn game_dir(name: &str, path: &str, top: bool) -> bool {
    let excluded = [
        ".git", ".svn", ".hg", ".cache", ".vs", ".venv", "__pycache__", "node_modules", "$Recycle.Bin",
        "System Volume Information", "$WinREAgent", "$SysReset", "Windows.old", "$WINDOWS.~BT",
        "$WINDOWS.~WS", "$GetCurrent", "Recovery", "PerfLogs", "Config.Msi", "MSOCache", "AppData",
        "WindowsApps", "steamapps",
    ];
    static WINDOWS: OnceLock<Option<String>> = OnceLock::new();
    !excluded.iter().any(|entry| name.eq_ignore_ascii_case(entry))
        && !(top && name.eq_ignore_ascii_case("ProgramData"))
        && !WINDOWS.get_or_init(|| std::env::var("SystemRoot").ok())
            .as_ref().is_some_and(|windows| path.eq_ignore_ascii_case(windows))
}

/// filhos de uma pasta, com os filtros da varredura (sem pastas do sistema, junções e as puladas)
fn list(path: &str, top: bool, profile: bool, mut f: impl FnMut(&[u16], bool, u64)) {
    list_raw(path, |name, attr, mtime| {
        let dir = attr & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
        if !dir || (attr & (FILE_ATTRIBUTE_SYSTEM.0 | FILE_ATTRIBUTE_REPARSE_POINT.0) == 0
            && !skip_dir(&String::from_utf16_lossy(name), top, profile))
        {
            f(name, dir, mtime);
        }
    });
}

fn list_raw(path: &str, mut f: impl FnMut(&[u16], u32, u64)) -> bool {
    let path = path.trim_end_matches('\\');
    let pattern = if path.len() > 240 && path.as_bytes().get(1) == Some(&b':') {
        format!("\\\\?\\{path}\\*")
    } else {
        format!("{path}\\*")
    };
    unsafe {
        let mut fd = WIN32_FIND_DATAW::default();
        let Ok(h) = FindFirstFileExW(pc(&wz(&pattern)), FindExInfoBasic, &mut fd as *mut _ as *mut _, FindExSearchNameMatch, None, FIND_FIRST_EX_LARGE_FETCH) else { return false };
        loop {
            let n = fd.cFileName.iter().position(|&c| c == 0).unwrap_or(260);
            let name = &fd.cFileName[..n];
            let dot = name == [b'.' as u16] || name == [b'.' as u16, b'.' as u16];
            if !dot {
                f(name, fd.dwFileAttributes, ft(&fd.ftLastWriteTime));
            }
            if FindNextFileW(h, &mut fd).is_err() {
                break;
            }
        }
        let _ = FindClose(h);
    }
    true
}
fn path_join(p: &str, n: &[u16]) -> String {
    format!("{p}\\{}", String::from_utf16_lossy(n))
}
/// subárvore de `path` no índice `ix`, com os filhos pendurados em `parent_ref`
fn crawl_from(ix: &mut Index, parent_ref: u32, path: &str, top: bool, profile: bool) {
    let mut stack: Vec<(u32, String, bool)> = vec![(parent_ref, path.to_string(), top)];
    while let Some((tid, tpath, ttop)) = stack.pop() {
        list(&tpath, ttop, profile, |n, dir, mt| {
            let id = ix.nodes.len() as u32;
            ix.nodes.push(Node { parent: tid, name: ix.names.len() as u32, len: n.len() as u16, dir: dir as u16, mtime: mt });
            ix.names.extend_from_slice(n);
            if dir {
                stack.push((id | (tid & LOCAL), path_join(&tpath, n), false));
            }
        });
    }
}
fn crawl(ix: &mut Index, root: &str, profile: bool) {
    let root_id = push_root(ix, root);
    crawl_from(ix, root_id, root, true, profile);
}
fn push_root(ix: &mut Index, root: &str) -> u32 {
    let root_id = ix.nodes.len() as u32;
    let w_: Vec<u16> = root.encode_utf16().collect();
    ix.nodes.push(Node { parent: ROOT, name: ix.names.len() as u32, len: w_.len() as u16, dir: 1, mtime: 0 });
    ix.names.extend_from_slice(&w_);
    root_id
}

/// Percorre os mesmos diretórios uma vez. Diretórios exclusivos dos jogos não entram no Spotlight.
fn crawl_games(
    ix: &mut Index,
    parent: Option<u32>,
    root: &str,
    profile: bool,
    game_root: bool,
    skip_profile: Option<&str>,
    paths: &mut Vec<PathBuf>,
) -> bool {
    let mut stack = vec![(parent, root.to_owned(), true, true)];
    let mut root_opened = false;
    while let Some((parent, path, top, collect)) = stack.pop() {
        let opened = list_raw(&path, |name, attr, mtime| {
            let dir = attr & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
            let ordinary = attr & (FILE_ATTRIBUTE_SYSTEM.0 | FILE_ATTRIBUTE_REPARSE_POINT.0) == 0;
            let label = String::from_utf16_lossy(name);
            let indexed = parent.filter(|id| !dir || (ordinary && !skip_dir(&label, top && id & LOCAL == 0, profile)));
            let child = indexed.map(|parent| {
                let id = ix.nodes.len() as u32;
                ix.nodes.push(Node { parent, name: ix.names.len() as u32, len: name.len() as u16, dir: dir as u16, mtime });
                ix.names.extend_from_slice(name);
                id | (parent & LOCAL)
            });
            if dir && (ordinary || child.is_some()) && (child.is_some() || collect) {
                let next = path_join(&path, name);
                let collect = collect
                    && game_dir(&label, &next, top && game_root)
                    && !skip_profile.is_some_and(|profile| next.eq_ignore_ascii_case(profile));
                if child.is_some() || collect {
                    stack.push((child, next, false, collect));
                }
            } else if !dir && collect && ordinary && indexed_candidate_name(OsStr::new(&label)) {
                paths.push(PathBuf::from(path_join(&path, name)));
            }
        });
        if top {
            root_opened = opened;
        }
    }
    root_opened
}
fn name_of(ix: &Index, n: &Node) -> String {
    String::from_utf16_lossy(&ix.names[n.name as usize..n.name as usize + n.len as usize])
}
fn path_of(ix: &Index, id: u32) -> String {
    let mut chain = Vec::new();
    let mut i = id;
    while i != ROOT {
        chain.push(i);
        i = ix.nodes[i as usize].parent;
    }
    chain.iter().rev().map(|&k| name_of(ix, &ix.nodes[k as usize])).collect::<Vec<_>>().join("\\")
}
// ---- arquivo salvo: cabeçalho, nós e os nomes
fn save(ix: &Index) {
    if file().is_empty() {
        return;
    }
    let tmp = format!("{}.novo", file());
    let r = (|| -> std::io::Result<()> {
        let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        f.write_all(&MAGIC.to_le_bytes())?;
        f.write_all(&VERSION.to_le_bytes())?;
        f.write_all(&(ix.nodes.len() as u64).to_le_bytes())?;
        f.write_all(&(ix.names.len() as u64).to_le_bytes())?;
        let nb = unsafe { std::slice::from_raw_parts(ix.nodes.as_ptr() as *const u8, ix.nodes.len() * std::mem::size_of::<Node>()) };
        f.write_all(nb)?;
        let sb = unsafe { std::slice::from_raw_parts(ix.names.as_ptr() as *const u8, ix.names.len() * 2) };
        f.write_all(sb)?;
        f.flush()
    })();
    if r.is_ok() {
        let _ = std::fs::rename(&tmp, file());
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}
fn load(ix: &mut Index) -> bool {
    let Ok(mut f) = std::fs::File::open(file()) else { return false };
    let mut h = [0u8; 24];
    if f.read_exact(&mut h).is_err() {
        return false;
    }
    let m = u32::from_le_bytes(h[0..4].try_into().unwrap());
    let v = u32::from_le_bytes(h[4..8].try_into().unwrap());
    let n = u64::from_le_bytes(h[8..16].try_into().unwrap());
    let c = u64::from_le_bytes(h[16..24].try_into().unwrap());
    if m != MAGIC || v != VERSION || n >= 50_000_000 || c >= 2_000_000_000 {
        return false;
    }
    ix.nodes = vec![Node::default(); n as usize];
    ix.names = vec![0u16; c as usize];
    let nb = unsafe { std::slice::from_raw_parts_mut(ix.nodes.as_mut_ptr() as *mut u8, ix.nodes.len() * std::mem::size_of::<Node>()) };
    let sb = unsafe { std::slice::from_raw_parts_mut(ix.names.as_mut_ptr() as *mut u8, ix.names.len() * 2) };
    f.read_exact(nb).is_ok() && f.read_exact(sb).is_ok()
}
fn rebuild(volumes: &[(PathBuf, u32)]) {
    let t0 = unsafe { GetTickCount() };
    let mut ix = Index { nodes: Vec::with_capacity(200_000), names: Vec::new() };
    let mut per_root = String::new();
    let mut paths = Vec::new();
    let rts = roots();
    let profile = rts.iter().find(|(_, profile)| *profile).map(|(root, _)| root.as_str());
    if let Some(profile) = profile {
        let id = push_root(&mut ix, profile);
        if volumes.iter().any(|(root, _)| contains_path(root, Path::new(profile))) {
            crawl_games(&mut ix, Some(id), profile, true, false, None, &mut paths);
            if let Some(programs) = local_programs(volumes) {
                crawl_games(&mut ix, None, &programs, false, false, None, &mut paths);
            }
        } else {
            crawl_from(&mut ix, id, profile, true, true);
        }
    }
    let mut scopes = Vec::new();
    for (volume, _) in volumes {
        let root = volume.to_str().unwrap().trim_end_matches('\\');
        let before = ix.nodes.len();
        let parent = rts.iter().any(|(indexed, profile)| !profile && indexed == root)
            .then(|| push_root(&mut ix, root));
        if crawl_games(&mut ix, parent, root, false, true, profile, &mut paths) {
            scopes.push(volume.clone());
        }
        per_root += &format!(" {root} {}", ix.nodes.len() - before);
    }
    let n = ix.nodes.len();
    ix.nodes.shrink_to_fit(); // sem a folga do crescimento
    ix.names.shrink_to_fit();
    save(&ix);
    ULTIMA_COMPLETA.store(agora_ft(), Ordering::Relaxed);
    replace_index(ix);
    DEAD.store(0, Ordering::Relaxed);
    READY.store(true, Ordering::Relaxed);
    log!("índice: {n} itens em {} ms ({per_root})", unsafe { GetTickCount() } - t0);
    game_catalog::refresh_all_indexed(paths, scopes, volumes.to_vec());
}

fn local_programs(volumes: &[(PathBuf, u32)]) -> Option<String> {
    let path = PathBuf::from(known(&FOLDERID_LocalAppData)).join("Programs");
    if path.is_absolute() && volumes.iter().any(|(volume, _)| contains_path(volume, &path)) {
        return path.into_os_string().into_string().ok();
    }
    None
}

fn contains_path(parent: &Path, path: &Path) -> bool {
    let mut path = path.components();
    parent.components().all(|component| {
        path.next().is_some_and(|next| {
            component.as_os_str().eq_ignore_ascii_case(next.as_os_str())
        })
    })
}

fn games_from_index(ix: &Index, volumes: &[PathBuf]) -> Vec<PathBuf> {
    let mut included = Vec::with_capacity(ix.nodes.len());
    let mut paths = Vec::new();
    for (id, node) in ix.nodes.iter().enumerate() {
        let valid = node.len != 0 && node.name as usize + node.len as usize <= ix.names.len();
        let include = valid && if node.parent == ROOT {
            let root = name_of(ix, node);
            let root = if root.ends_with(':') { PathBuf::from(format!("{root}\\")) } else { PathBuf::from(root) };
            volumes.iter().any(|volume| contains_path(volume, &root))
        } else {
            included.get(node.parent as usize).copied().unwrap_or(false)
        };
        included.push(include);
        if include && node.parent != ROOT && node.dir == 0
            && indexed_candidate_name(OsStr::new(&name_of(ix, node)))
        {
            paths.push(PathBuf::from(path_of(ix, id as u32)));
        }
    }
    paths
}

/// Na migração, reutiliza os arquivos já indexados e completa as áreas excluídas do Spotlight.
fn games_from_existing_index(volumes: &[(PathBuf, u32)]) {
    let rts = roots();
    let fixed: Vec<_> = volumes.iter().filter(|(volume, _)| {
        rts.iter().any(|(root, profile)| !profile && volume.to_string_lossy().trim_end_matches('\\') == root)
    }).map(|(volume, _)| volume.clone()).collect();
    let mut paths = games_from_index(&IDX.read().unwrap(), &fixed);
    let mut scratch = Index::default();
    let profile = rts.iter().find(|(_, profile)| *profile).map(|(root, _)| root.as_str());
    if let Some(programs) = local_programs(volumes) {
        crawl_games(&mut scratch, None, &programs, false, false, None, &mut paths);
    }
    let mut scopes = Vec::new();
    for (volume, _) in volumes {
        let root = volume.to_str().unwrap().trim_end_matches('\\');
        let opened = if fixed.contains(volume) {
            list_raw(root, |name, attr, _| {
                let label = String::from_utf16_lossy(name);
                let next = path_join(root, name);
                if attr & FILE_ATTRIBUTE_DIRECTORY.0 != 0
                    && attr & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
                    && (attr & FILE_ATTRIBUTE_SYSTEM.0 != 0 || skip_dir(&label, true, false))
                    && game_dir(&label, &next, true)
                    && !profile.is_some_and(|profile| next.eq_ignore_ascii_case(profile))
                {
                    crawl_games(&mut scratch, None, &next, false, false, profile, &mut paths);
                }
            })
        } else {
            crawl_games(&mut scratch, None, root, false, true, None, &mut paths)
        };
        if opened {
            scopes.push(volume.clone());
        }
    }
    game_catalog::refresh_indexed(paths, scopes, volumes.to_vec());
}

/// Só os volumes que entraram ou mudaram de identidade precisam ser lidos do disco.
fn volumes_changed(previous: &[(PathBuf, u32)], current: &[(PathBuf, u32)]) {
    let rts = roots();
    let mut added = Index::default();
    let mut scopes = Vec::new();
    let mut paths = Vec::new();
    let added_volumes: Vec<_> = current.iter().filter(|volume| !previous.contains(volume)).cloned().collect();
    if let Some(programs) = local_programs(&added_volumes) {
        crawl_games(&mut added, None, &programs, false, false, None, &mut paths);
    }
    for (volume, _) in &added_volumes {
        let root = volume.to_str().unwrap().trim_end_matches('\\');
        let parent = rts.iter().any(|(indexed, profile)| !profile && indexed == root)
            .then(|| push_root(&mut added, root));
        if crawl_games(&mut added, parent, root, false, true, None, &mut paths) {
            scopes.push(volume.clone());
        }
    }

    let removed: Vec<_> = previous.iter().filter(|volume| !current.contains(volume))
        .map(|(root, _)| root.to_string_lossy().trim_end_matches('\\').to_owned()).collect();
    if !removed.is_empty() || !added.nodes.is_empty() {
        let mut ix = IDX.write().unwrap();
        let mut gone = Vec::with_capacity(ix.nodes.len());
        for id in 0..ix.nodes.len() {
            let node = &ix.nodes[id];
            let dead = if node.parent == ROOT {
                removed.iter().any(|root| root.eq_ignore_ascii_case(&name_of(&ix, node)))
            } else {
                gone.get(node.parent as usize).copied().unwrap_or(false)
            };
            gone.push(dead);
            if dead && ix.nodes[id].len > 0 {
                ix.nodes[id].len = 0;
                ix.nodes[id].dir = 0;
                DEAD.fetch_add(1, Ordering::Relaxed);
            }
        }
        let base = ix.nodes.len() as u32;
        let name_base = ix.names.len() as u32;
        ix.nodes.extend(added.nodes.into_iter().map(|mut node| {
            if node.parent != ROOT {
                node.parent += base;
            }
            node.name += name_base;
            node
        }));
        ix.names.extend_from_slice(&added.names);
        clear_prefixes();
    }
    game_catalog::refresh_indexed(paths, scopes, current.to_vec());
}
// ---- atualização só do que mudou: o aviso diz QUAL pasta mudou; só os filhos dela são relidos e comparados. O que
// sumiu fica apagado (nome vazio: a busca pula); o que é novo entra no fim. A varredura completa só volta para limpar
// (apagados passando de 1/6 do índice), ao ligar/desligar um disco ou se o Windows perder avisos.
fn noise_file(n: &str) -> bool {
    if n.is_empty() || n.starts_with('~') || n.ends_with('~') {
        return true;
    }
    let l = n.to_lowercase();
    [".tmp", ".crdownload", ".part", ".partial", ".download", ".lock", ".swp", ".temp", ".etl"].iter().any(|e| l.len() > e.len() && l.ends_with(e))
}
/// a mudança em `rel` (caminho a partir da raiz) importa para o índice?
fn relevant(rel: &str, profile: bool) -> bool {
    let parts: Vec<&str> = rel.split('\\').collect();
    for (i, comp) in parts.iter().enumerate() {
        let top = i == 0;
        if i + 1 == parts.len() {
            return !noise_file(comp) && !skip_dir(comp, top, profile);
        }
        if comp.is_empty() || skip_dir(comp, top, profile) {
            return false;
        }
    }
    false
}
/// relê os filhos destas pastas e aplica a diferença no índice. false: não deu (refazer tudo)
fn incremental(
    dirs: &[String],
    volumes: &[(PathBuf, u32)],
    game_paths: &mut Vec<PathBuf>,
    game_scopes: &mut Vec<PathBuf>,
) -> bool {
    let t0 = unsafe { GetTickCount() };
    let rts = roots();
    struct Target {
        id: u32,
        path: String,
        top: bool,
        profile: bool,
    }
    #[derive(Clone, Copy)]
    struct Kid {
        id: u32,
        mtime: u64,
        dir: bool,
    }
    let mut targets: Vec<Target> = Vec::new();
    let mut kids: HashMap<u32, BTreeMap<String, Kid>> = HashMap::new();
    {
        let ix = IDX.read().unwrap();
        let n_ = ix.nodes.len() as u32;
        let mut root_ids: HashMap<String, u32> = HashMap::new();
        for i in 0..n_ {
            let n = &ix.nodes[i as usize];
            if n.parent == ROOT && n.len > 0 {
                root_ids.insert(lower(&name_of(&ix, n)), i);
            }
        }
        for d in dirs {
            let dl = d.to_lowercase();
            let Some((ri, best)) = rts
                .iter()
                .enumerate()
                .filter(|(_, (rp, _))| {
                    let rl = rp.to_lowercase();
                    dl.starts_with(&rl) && (dl.len() == rl.len() || dl.as_bytes()[rl.len()] == b'\\')
                })
                .map(|(i, (rp, _))| (i, rp.len()))
                .max_by_key(|x| x.1)
            else {
                continue;
            };
            let Some(&root_id) = root_ids.get(&lower(&rts[ri].0)) else { return false }; // raiz nova (disco): varredura completa
            let mut cur = root_id;
            let mut cur_path = rts[ri].0.clone();
            if d.len() > best + 1 {
                for comp in d[best + 1..].split('\\') {
                    // desce pelos nomes até onde o índice conhece
                    let cw: Vec<u16> = comp.encode_utf16().collect();
                    let next = ((cur + 1)..n_).find(|&j| {
                        let n = &ix.nodes[j as usize];
                        n.parent == cur && n.dir != 0 && n.len as usize == cw.len() && String::from_utf16_lossy(&ix.names[n.name as usize..n.name as usize + n.len as usize]).eq_ignore_ascii_case(comp)
                    });
                    let Some(next) = next else { break }; // pasta nova: relê a de cima (a nova entra inteira)
                    cur = next;
                    cur_path = format!("{cur_path}\\{comp}");
                }
            }
            if !targets.iter().any(|t| t.id == cur) {
                targets.push(Target { id: cur, path: cur_path, top: ix.nodes[cur as usize].parent == ROOT, profile: rts[ri].1 });
            }
        }
        if targets.is_empty() {
            return true;
        }
        for t in &targets {
            kids.insert(t.id, BTreeMap::new());
        }
        for i in 0..n_ {
            let n = &ix.nodes[i as usize];
            if n.len == 0 || n.parent == ROOT {
                continue;
            }
            if let Some(m) = kids.get_mut(&n.parent) {
                m.insert(lower(&name_of(&ix, n)), Kid { id: i, mtime: n.mtime, dir: n.dir != 0 });
            }
        }
    }
    // sem trava: lê as pastas no disco e monta a diferença
    let mut add = Index::default();
    let mut gone: Vec<u32> = Vec::new();
    let mut touch: Vec<(u32, u64)> = Vec::new();
    for t in &targets {
        let old = kids.get(&t.id).cloned().unwrap_or_default();
        let mut seen = BTreeSet::new();
        list(&t.path, t.top, t.profile, |n, dir, mt| {
            let key = String::from_utf16_lossy(n).to_lowercase();
            seen.insert(key.clone());
            if let Some(k) = old.get(&key) {
                if k.dir == dir {
                    if k.mtime != mt {
                        touch.push((k.id, mt));
                    }
                    return;
                }
                gone.push(k.id); // virou pasta/arquivo
            }
            let id = add.nodes.len() as u32;
            add.nodes.push(Node { parent: t.id, name: add.names.len() as u32, len: n.len() as u16, dir: dir as u16, mtime: mt });
            add.names.extend_from_slice(n);
            if dir {
                let path = path_join(&t.path, n);
                if game_dir(&key, &path, false)
                    && volumes.iter().any(|(root, _)| contains_path(root, Path::new(&path)))
                {
                    if crawl_games(&mut add, Some(id | LOCAL), &path, t.profile, false, None, game_paths) {
                        game_scopes.push(PathBuf::from(path));
                    }
                } else {
                    crawl_from(&mut add, id | LOCAL, &path, false, t.profile);
                }
            }
        });
        for (k, v) in &old {
            if !seen.contains(k) {
                gone.push(v.id);
            }
        }
    }
    if gone.is_empty() && add.nodes.is_empty() && touch.is_empty() {
        return true;
    }
    let mut ix = IDX.write().unwrap();
    let n_ = ix.nodes.len() as u32;
    let mut dead = 0u64;
    if !gone.is_empty() {
        // apaga a subárvore (o pai sempre vem antes do filho no índice)
        let mut d = vec![false; n_ as usize];
        for &g in &gone {
            if g < n_ {
                d[g as usize] = true;
            }
        }
        for i in 0..n_ as usize {
            let p = ix.nodes[i].parent;
            if !d[i] && p != ROOT && (p as usize) < i && d[p as usize] {
                d[i] = true;
            }
            if d[i] && ix.nodes[i].len > 0 {
                ix.nodes[i].len = 0;
                ix.nodes[i].dir = 0;
                dead += 1;
            }
        }
    }
    for (id, mt) in &touch {
        if *id < n_ {
            ix.nodes[*id as usize].mtime = *mt;
        }
    }
    // cresce só o que entra (com ~1,5% de folga): o push/extend dobrava a capacidade na primeira atualização depois de
    // carregar e os nomes ficavam com 147 MB para 74 usados (medido em 27/11/2026)
    fn crescer<T>(v: &mut Vec<T>, mais: usize) {
        if v.capacity() - v.len() < mais {
            v.reserve_exact(mais + v.len() / 64);
        }
    }
    let (na, nn) = (add.nodes.len(), add.names.len());
    crescer(&mut ix.nodes, na);
    crescer(&mut ix.names, nn);
    let (base, name_base) = (n_, ix.names.len() as u32);
    for mut n in add.nodes.iter().copied() {
        if n.parent != ROOT && n.parent & LOCAL != 0 {
            n.parent = (n.parent & !LOCAL) + base;
        }
        n.name += name_base;
        ix.nodes.push(n);
    }
    ix.names.extend_from_slice(&add.names);
    clear_prefixes();
    DEAD.fetch_add(dead, Ordering::Relaxed);
    log!("índice: {} pasta(s) relidas em {} ms (+{}, -{dead})", targets.len(), unsafe { GetTickCount() } - t0, add.nodes.len());
    true
}
// ---- o vigia: as pastas de cima de cada raiz (as que entram no índice)
struct Watch {
    dir: HANDLE,
    ev: HANDLE,
    ov: Box<OVERLAPPED>,
    base: String,
    root: String,
    profile: Option<bool>,
    recursive: bool,
    installed: bool,
    buf: Vec<u8>,
}
fn arm(w_: &mut Watch) -> bool {
    unsafe {
        let _ = ResetEvent(w_.ev);
        *w_.ov = OVERLAPPED { hEvent: w_.ev, ..Default::default() };
        let mut filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME;
        if w_.installed {
            filter |= FILE_NOTIFY_CHANGE_LAST_WRITE;
        }
        ReadDirectoryChangesW(w_.dir, w_.buf.as_mut_ptr() as *mut _, w_.buf.len() as u32, w_.recursive, filter, None, Some(&mut *w_.ov), None).is_ok()
    }
}
fn make_watches(volumes: &[(PathBuf, u32)], manifests: &[PathBuf]) -> Vec<Watch> {
    let mut ws: Vec<Watch> = Vec::new();
    let add = |ws: &mut Vec<Watch>, path: String, root: &str, profile: Option<bool>, rec: bool, installed: bool| {
        unsafe {
            let Ok(d) = CreateFileW(pc(&wz(&path)), FILE_LIST_DIRECTORY.0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, None, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED, None) else { return };
            let Ok(ev) = CreateEventW(None, true, false, None) else {
                let _ = CloseHandle(d);
                return;
            };
            let mut w_ = Watch { dir: d, ev, ov: Box::default(), base: path, root: root.to_string(), profile, recursive: rec, installed, buf: vec![0u8; 64 * 1024] };
            if !arm(&mut w_) {
                let _ = CloseHandle(w_.dir);
                let _ = CloseHandle(w_.ev);
                return;
            }
            ws.push(w_);
        }
    };
    for path in manifests {
        if let Some(path) = path.to_str() {
            add(&mut ws, path.to_owned(), path, None, false, true);
        }
    }
    if let Some(programs) = local_programs(volumes) {
        add(&mut ws, programs.clone(), &programs, None, true, false);
    }
    for (volume, _) in volumes {
        let root = volume.to_str().unwrap();
        if unsafe { GetDriveTypeW(pc(&wz(root))) } == 2 {
            add(&mut ws, root.to_owned(), root.trim_end_matches('\\'), None, true, false);
        }
    }
    for (root, profile) in roots() {
        add(&mut ws, format!("{root}\\"), &root, Some(profile), false, false); // a própria raiz, sem subpastas
        let Ok(rd) = std::fs::read_dir(format!("{root}\\")) else { continue };
        for e in rd.flatten() {
            let Ok(md) = e.metadata() else { continue };
            use std::os::windows::fs::MetadataExt;
            let a = md.file_attributes();
            if a & FILE_ATTRIBUTE_DIRECTORY.0 == 0 || a & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_SYSTEM.0) != 0 {
                continue;
            }
            let n = e.file_name().to_string_lossy().to_string();
            if skip_dir(&n, true, profile) {
                let path = format!("{root}\\{n}");
                if !profile && game_dir(&n, &path, true)
                    && !n.eq_ignore_ascii_case("Users")
                {
                    add(&mut ws, path, &root, None, true, false);
                }
                continue;
            }
            add(&mut ws, format!("{root}\\{n}"), &root, Some(profile), true, false);
        }
    }
    ws
}
fn wait_watch(ws: &[Watch], cursor: &mut usize) -> Option<usize> {
    const GROUP_SIZE: usize = 64; // MAXIMUM_WAIT_OBJECTS
    let groups = ws.len().div_ceil(GROUP_SIZE);
    if groups == 0 {
        std::thread::sleep(std::time::Duration::from_secs(2));
        return None;
    }
    let start = *cursor % groups;
    for step in 0..groups {
        let group = (start + step) % groups;
        let base = group * GROUP_SIZE;
        let evs: Vec<_> = ws[base..ws.len().min(base + GROUP_SIZE)].iter().map(|watch| watch.ev).collect();
        let timeout = if groups == 1 { 2000 } else if step == 0 { 125 } else { 0 };
        let result = unsafe { WaitForMultipleObjects(&evs, false, timeout) }.0 as usize;
        if result < evs.len() {
            *cursor = group + 1;
            return Some(base + result);
        }
    }
    None
}
fn game_change_scope(path: &Path) -> PathBuf {
    let Some(name) = path.file_name() else { return path.to_path_buf() };
    let mut scope = if indexed_candidate_name(name) { path.parent().unwrap_or(path) } else { path };
    let mut unreal = false;
    // Os marcadores e executáveis de Unreal e Unity ficam às vezes em subpastas do jogo.
    while scope.file_name().is_some_and(|name| {
        let name = name.to_string_lossy().to_ascii_lowercase();
        unreal |= matches!(name.as_str(), "binaries" | "paks");
        matches!(name.as_str(), "binaries" | "win64" | "win32" | "x64" | "x86" | "plugins" | "mono" | "data" | "paks" | "content" | "projectsettings")
            || name.ends_with("_data")
    }) {
        scope = scope.parent().unwrap();
    }
    if unreal {
        if let Some(enclosing) = scope.parent().filter(|parent| parent.join("Engine").is_dir()) {
            scope = enclosing;
        }
    }
    scope.to_path_buf()
}

fn refresh_game_changes(
    changes: &BTreeSet<PathBuf>,
    volumes: &[(PathBuf, u32)],
    mut paths: Vec<PathBuf>,
    mut scopes: Vec<PathBuf>,
) {
    let mut scratch = Index::default();
    for path in changes {
        if !volumes.iter().any(|(volume, _)| volume != path && contains_path(volume, path))
            || scopes.iter().any(|scope| contains_path(scope, path))
        {
            continue;
        }
        let Some(name) = path.file_name().and_then(OsStr::to_str) else { continue };
        let Some(path_text) = path.to_str() else { continue };
        if !game_dir(name, path_text, false) {
            continue;
        }
        use std::os::windows::fs::MetadataExt;
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_dir() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 => {
                if crawl_games(&mut scratch, None, path_text, false, false, None, &mut paths) {
                    scopes.push(path.clone());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => scopes.push(path.clone()),
            _ => {}
        }
    }
    if !scopes.is_empty() {
        log!("jogos: {} pasta(s) atualizadas", scopes.len());
        game_catalog::refresh_indexed(paths, scopes, volumes.to_vec());
    }
}

pub fn installed_changed() {
    INSTALLED_CHANGED.store(true, Ordering::Release);
}
fn free_watches(ws: &mut Vec<Watch>) {
    for w_ in ws.drain(..) {
        unsafe {
            let _ = CancelIo(w_.dir);
            let _ = GetOverlappedResult(w_.dir, &*w_.ov, &mut 0, true);
            let _ = CloseHandle(w_.dir);
            let _ = CloseHandle(w_.ev);
        }
    }
}
/// marca de "o Shell estava rodando com o índice em dia" (indice.db.vivo): a última volta do vigia e a última varredura
/// completa (FILETIMEs); sem ela cada reinício varria os ~940 mil itens de todos os discos
fn grava_vivo() {
    let mut b = agora_ft().to_le_bytes().to_vec();
    b.extend_from_slice(&ULTIMA_COMPLETA.load(Ordering::Relaxed).to_le_bytes());
    let _ = std::fs::write(format!("{}.vivo", file()), b);
}
fn le_vivo() -> Option<(u64, u64)> {
    let b = std::fs::read(format!("{}.vivo", file())).ok()?;
    if b.len() < 16 {
        return None;
    }
    Some((u64::from_le_bytes(b[0..8].try_into().ok()?), u64::from_le_bytes(b[8..16].try_into().ok()?)))
}
fn watcher(mut volumes: Vec<(PathBuf, u32)>) {
    let mut manifests = manifest_watch_dirs();
    let mut ws = make_watches(&volumes, &manifests);
    let mut drives = unsafe { GetLogicalDrives() };
    let (mut last_change, mut last_build, mut last_save) = (0u32, unsafe { GetTickCount() }, unsafe { GetTickCount() });
    let mut pending: BTreeSet<String> = BTreeSet::new(); // pastas que mudaram (caminho completo)
    let mut games_pending = BTreeSet::new();
    let mut last_volume_poll = unsafe { GetTickCount() };
    let mut watch_changed = false;
    let mut manifest_changed_at: Option<u32> = None;
    let mut game_changes_at: Option<(u32, u32)> = None;
    let (mut full, mut unsaved) = (false, false);
    let mut vivo_at = 0u32;
    let mut watch_cursor = 0;
    loop {
        let now0 = unsafe { GetTickCount() };
        if vivo_at == 0 || now0.wrapping_sub(vivo_at) > 60000 {
            vivo_at = now0 | 1;
            grava_vivo();
        }
        if let Some(ready) = wait_watch(&ws, &mut watch_cursor) {
            let w_ = &mut ws[ready];
            let mut got = 0u32;
            if unsafe { GetOverlappedResult(w_.dir, &*w_.ov, &mut got, false) }.is_err() || got == 0 {
                if w_.installed {
                    manifest_changed_at = Some(now0);
                } else {
                    full = true; // estourou: perdeu avisos
                }
            } else {
                let mut off = 0usize;
                loop {
                    let fi = unsafe { &*(w_.buf.as_ptr().add(off) as *const FILE_NOTIFY_INFORMATION) };
                    let nlen = fi.FileNameLength as usize / 2;
                    let rel = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(fi.FileName.as_ptr(), nlen) });
                    if w_.installed {
                        let label = rel.to_ascii_lowercase();
                        if matches!(label.as_str(), "libraryfolders.vdf" | "steamapps" | "manifests" | "steam" | "epic" | "epicgameslauncher" | "data")
                            || label.starts_with("appmanifest_") && label.ends_with(".acf")
                            || label.ends_with(".item")
                        {
                            manifest_changed_at = Some(now0);
                        }
                        if fi.NextEntryOffset == 0 {
                            break;
                        }
                        off += fi.NextEntryOffset as usize;
                        continue;
                    }
                    let full_path = format!("{}{}{rel}", w_.base, if w_.base.ends_with('\\') { "" } else { "\\" });
                    let from_root = if full_path.len() > w_.root.len() + 1 { full_path[w_.root.len() + 1..].to_string() } else { String::new() };
                    if w_.profile.is_some_and(|profile| !from_root.is_empty() && relevant(&from_root, profile)) {
                        let mut parent = full_path[..full_path.rfind('\\').unwrap_or(0)].to_string();
                        if parent.len() <= w_.root.len() {
                            parent = w_.root.clone(); // mudou direto na raiz ("C:")
                        }
                        pending.insert(parent);
                        last_change = unsafe { GetTickCount() };
                    }
                    let path = Path::new(&full_path);
                    let mut ancestor = PathBuf::from(format!("{}\\", w_.root));
                    if !from_root.is_empty() && from_root.split('\\').enumerate().all(|(i, name)| {
                        ancestor.push(name);
                        game_dir(name, &ancestor.to_string_lossy(), i == 0 && w_.root.ends_with(':'))
                    }) {
                        let candidate = path.file_name().is_some_and(indexed_candidate_name);
                        let is_added_dir = matches!(fi.Action, FILE_ACTION_ADDED | FILE_ACTION_RENAMED_NEW_NAME)
                            && !candidate && !noise_file(path.file_name().and_then(OsStr::to_str).unwrap_or_default())
                            && path.is_dir();
                        // Para remoções não é possível consultar o atributo de diretório.
                        let scope = game_change_scope(path);
                        let removed = matches!(fi.Action, FILE_ACTION_REMOVED | FILE_ACTION_RENAMED_OLD_NAME)
                            && !candidate && game_catalog::has_indexed_game_under(&scope);
                        if candidate || is_added_dir || removed {
                            games_pending.insert(scope);
                            let time = unsafe { GetTickCount() };
                            game_changes_at = Some((game_changes_at.map_or(time, |(first, _)| first), time));
                            watch_changed |= !w_.recursive && (is_added_dir || (removed && !candidate));
                        }
                    }
                    if fi.NextEntryOffset == 0 {
                        break;
                    }
                    off += fi.NextEntryOffset as usize;
                }
            }
            if !arm(w_) {
                watch_changed = true;
            }
        }
        let (now, d) = unsafe { (GetTickCount(), GetLogicalDrives()) };
        if d != drives || now.wrapping_sub(last_volume_poll) >= 30000 {
            last_volume_poll = now;
            drives = d;
            let current = local_volumes();
            if current != volumes {
                unsafe { let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN); }
                volumes_changed(&volumes, &current);
                unsafe { let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END); }
                volumes = current;
                manifests = manifest_watch_dirs();
                watch_changed = true;
                unsaved = true;
            }
        }
        let calm = now.wrapping_sub(last_change) > 3000;
        let games_calm = game_changes_at.is_some_and(|(first, last)| {
            now.wrapping_sub(last) > 3000 || now.wrapping_sub(first) > 15000
        });
        // modo jogo: as pastas ficam anotadas em `pending` e entram quando o jogo fechar
        if jogo::ativo() {
            continue;
        }
        let mut game_paths = Vec::new();
        let mut game_scopes = Vec::new();
        if (full && calm && now.wrapping_sub(last_build) > 120000) || (!full && !pending.is_empty() && calm) {
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN); // CPU e disco em prioridade de fundo
            }
            let mut ok = !full && pending.len() <= 300;
            if ok {
                ok = incremental(&pending.iter().cloned().collect::<Vec<_>>(), &volumes, &mut game_paths, &mut game_scopes);
                let total = IDX.read().unwrap().nodes.len() as u64;
                if ok && DEAD.load(Ordering::Relaxed) * 6 > total {
                    ok = false; // muito apagado: limpa com a varredura completa
                }
                if ok {
                    unsaved = true;
                }
            }
            if !ok {
                rebuild(&volumes);
                games_pending.clear();
                game_changes_at = None;
                game_paths.clear();
                game_scopes.clear();
                last_build = unsafe { GetTickCount() };
                last_save = last_build;
                unsaved = false;
            }
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
            }
            pending.clear();
            full = false;
        }
        if games_calm || !game_scopes.is_empty() {
            unsafe { let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN); }
            refresh_game_changes(&games_pending, &volumes, game_paths, game_scopes);
            unsafe { let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END); }
            games_pending.clear();
            game_changes_at = None;
        }
        let manifest_is_calm = manifest_changed_at.is_some_and(|change| now.wrapping_sub(change) > 3000);
        if INSTALLED_CHANGED.swap(false, Ordering::AcqRel) || manifest_is_calm {
            game_catalog::refresh_installed();
            manifest_changed_at = None;
            let current = manifest_watch_dirs();
            if manifests != current {
                manifests = current;
                watch_changed = true;
            }
        }
        if calm && watch_changed {
            free_watches(&mut ws);
            ws = make_watches(&volumes, &manifests);
            watch_changed = false;
        }
        if unsaved && unsafe { GetTickCount() }.wrapping_sub(last_save) > 10 * 60 * 1000 {
            // o arquivo salvo, no máximo a cada 10 min
            save(&IDX.read().unwrap());
            last_save = unsafe { GetTickCount() };
            unsaved = false;
        }
    }
}
pub fn start() {
    let _ = FILE.set(format!("{}\\Shell\\indice.db", known(&FOLDERID_RoamingAppData)));
    std::thread::spawn(|| {
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
        let mut ix = Index::default();
        let loaded = load(&mut ix);
        if loaded {
            let n = ix.nodes.len();
            replace_index(ix);
            READY.store(true, Ordering::Relaxed);
            log!("índice: {n} itens lidos do disco");
        }
        // o Shell só reiniciou (o índice foi gravado há pouco pelo vigia): vai direto para o vigia
        let mut recente = false;
        if loaded {
            let agora = agora_ft();
            let min = 60u64 * 10_000_000;
            if let Some((vivo, completa)) = le_vivo() {
                ULTIMA_COMPLETA.store(completa, Ordering::Relaxed);
                // o vigia estava rodando há menos de 15 min e a última varredura completa tem menos de 24 h
                recente = agora > vivo && agora - vivo < 15 * min && completa != 0
                    && agora.saturating_sub(completa) < 24 * 60 * min;
            } else if let Ok(m) = std::fs::metadata(file()) {
                use std::os::windows::fs::MetadataExt;
                let f = m.last_write_time();
                recente = agora > f && agora - f < 15 * min;
            }
        }
        let mut volumes = local_volumes();
        if recente {
            log!("índice: gravado há pouco (o Shell só reiniciou): sem a varredura completa");
            if !game_catalog::indexed_cache_ready(&volumes) {
                unsafe { let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN); }
                if let Some(previous) = game_catalog::indexed_cached_roots() {
                    volumes_changed(&previous, &volumes);
                    save(&IDX.read().unwrap());
                } else {
                    games_from_existing_index(&volumes);
                }
                unsafe { let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END); }
            }
        } else {
            if loaded {
                // Com o índice salvo a busca já funciona: a varredura nova espera o login assentar.
                let t = if unsafe { GetTickCount64() } < 10 * 60 * 1000 { 4 * 60 } else { 30 };
                std::thread::sleep(std::time::Duration::from_secs(t));
                volumes = local_volumes();
            }
            while jogo::ativo() {
                std::thread::sleep(std::time::Duration::from_secs(5)); // a varredura da abertura espera o jogo fechar
            }
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
            }
            rebuild(&volumes); // atualiza o que mudou enquanto o Shell estava fechado
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
            }
        }
        watcher(volumes);
    });
}
pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}
/// busca pelo nome (`folded`: minúsculas sem acento); nota pelo lugar onde casou, depois os mais recentes
pub fn search(folded: &str, max: usize, cancelled: impl Fn() -> bool, out: &mut Vec<Hit>) {
    if folded.is_empty() || max == 0 || !ready() {
        return;
    }
    let ix = IDX.read().unwrap();
    let q: Vec<u16> = folded.encode_utf16().collect();
    // O lock do índice mantém os ids válidos até o fim da consulta; mutações invalidam
    // todos os prefixos sob o mesmo lock de escrita. Um prefixo contém todos os candidatos.
    let cached = PREFIXES.lock().unwrap().iter().filter(|prefix| q.starts_with(&prefix.query))
        .max_by_key(|prefix| prefix.query.len()).map(|prefix| Arc::clone(&prefix.ids));
    let first = q[0];
    let tail = &q[1..];
    let fold = fold_table();
    let mut cands: Vec<(u32, i32, u64)> = Vec::new();
    let mut match_node = |id: u32| {
        let n = &ix.nodes[id as usize];
        if n.parent == ROOT || (n.len as usize) < q.len() {
            return;
        }
        let s_ = &ix.names[n.name as usize..n.name as usize + n.len as usize];
        let Some(hit) = s_.windows(q.len()).position(|w_| {
            fold[w_[0] as usize] == first && w_[1..].iter().zip(tail).all(|(a, b)| fold[*a as usize] == *b)
        }) else { return };
        let score = if hit == 0 {
            if s_.len() == q.len() {
                120
            } else {
                100
            }
        } else if [b' ', b'-', b'_', b'.'].iter().any(|&c| s_[hit - 1] == c as u16) {
            80
        } else {
            50
        };
        cands.push((id, score, n.mtime));
    };
    if let Some(ids) = cached {
        for (i, &id) in ids.iter().enumerate() {
            if i & 0x0FFF == 0 && cancelled() {
                return;
            }
            match_node(id);
        }
    } else {
        for i in 0..ix.nodes.len() {
            if i & 0xFFFF == 0 && cancelled() {
                return;
            }
            match_node(i as u32);
        }
    }
    if cancelled() {
        return;
    }
    if cands.len() <= PREFIX_CANDIDATE_LIMIT {
        let ids = cands.iter().map(|candidate| candidate.0).collect();
        let mut prefixes = PREFIXES.lock().unwrap();
        prefixes.retain(|prefix| prefix.query != q);
        prefixes.push_front(Prefix { query: q, ids });
        prefixes.truncate(PREFIX_CACHE_SIZE);
    }
    let order = |a: &(u32, i32, u64), b: &(u32, i32, u64)| b.1.cmp(&a.1).then(b.2.cmp(&a.2)).then(a.0.cmp(&b.0));
    if cands.len() > max {
        cands.select_nth_unstable_by(max, order);
        cands.truncate(max);
    }
    cands.sort_unstable_by(order);
    for (id, score, _) in cands {
        let n = &ix.nodes[id as usize];
        out.push(Hit { path: path_of(&ix, id), name: name_of(&ix, n), dir: n.dir != 0, score });
    }
}
pub fn count() -> usize {
    IDX.read().unwrap().nodes.len()
}
/// teste só de leitura (--teste-indice=<termo>): lê o indice.db salvo e busca, sem varrer nem gravar nada
pub fn teste(q: &str) {
    let _ = FILE.set(format!("{}\\Shell\\indice.db", known(&FOLDERID_RoamingAppData)));
    let t0 = unsafe { GetTickCount() };
    let mut ix = Index::default();
    if !load(&mut ix) {
        println!("índice: não deu para ler {}", file());
        return;
    }
    let n = ix.nodes.len();
    replace_index(ix);
    READY.store(true, Ordering::Relaxed);
    let t1 = unsafe { GetTickCount() };
    let mut hits = Vec::new();
    let q = q.to_lowercase();
    search(&q, 10, || false, &mut hits);
    println!("índice: {n} itens lidos em {} ms; busca \"{q}\" em {} ms, {} resultados", t1 - t0, unsafe { GetTickCount() } - t1, hits.len());
    for h in hits.iter().take(5) {
        println!("  {} {} ({})", h.score, h.path, if h.dir { "pasta" } else { "arquivo" });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(names: impl IntoIterator<Item = String>) -> Index {
        let mut ix = Index::default();
        for (i, label) in std::iter::once("C:\\Fixture".into()).chain(names).enumerate() {
            let name = ix.names.len() as u32;
            ix.names.extend(label.encode_utf16());
            ix.nodes.push(Node {
                name,
                len: (ix.names.len() as u32 - name) as u16,
                parent: if i == 0 { ROOT } else { 0 },
                dir: u16::from(i == 0),
                mtime: i as u64,
            });
        }
        ix
    }

    fn lookup(query: &str) -> Vec<(String, String, i32, bool)> {
        let mut hits = Vec::new();
        search(query, 2, || false, &mut hits);
        hits.into_iter().map(|hit| (hit.path, hit.name, hit.score, hit.dir)).collect()
    }

    #[test]
    fn game_migration_uses_matching_local_roots_and_candidate_names() {
        let ix = fixture(["Jogo.exe".into(), "Jogo.pck".into(), "readme.txt".into()]);
        assert_eq!(
            games_from_index(&ix, &[PathBuf::from("c:\\")]),
            [PathBuf::from("C:\\Fixture\\Jogo.exe"), PathBuf::from("C:\\Fixture\\Jogo.pck")]
        );
        assert!(games_from_index(&ix, &[PathBuf::from("D:\\")]).is_empty());
        assert!(!contains_path(Path::new("C:\\Games"), Path::new("C:\\GamesBackup\\Jogo.exe")));
    }

    #[test]
    fn game_scope_covers_related_payload_without_crawling_the_whole_library() {
        for changed in [
            "H:\\Downloads\\Jogo\\Jogo.exe",
            "H:\\Downloads\\Jogo\\Jogo_Data\\globalgamemanagers",
            "H:\\Downloads\\Jogo\\Jogo_Data",
        ] {
            assert_eq!(game_change_scope(Path::new(changed)), PathBuf::from("H:\\Downloads\\Jogo"));
        }
        assert_eq!(
            game_change_scope(Path::new("H:\\Downloads\\Jogo")),
            PathBuf::from("H:\\Downloads\\Jogo")
        );
    }

    #[test]
    fn waits_include_watches_after_the_windows_handle_limit() {
        let mut ws = Vec::new();
        for i in 0..65 {
            let ev = unsafe { CreateEventW(None, true, i == 64, None) }.unwrap();
            ws.push(Watch {
                ev, dir: HANDLE::default(), ov: Box::default(), base: String::new(),
                root: String::new(), profile: None, recursive: false, installed: false,
                buf: Vec::new(),
            });
        }
        let mut cursor = 0;
        let ready = wait_watch(&ws, &mut cursor);
        for watch in ws {
            unsafe { let _ = CloseHandle(watch.ev); }
        }
        assert_eq!(ready, Some(64));
    }

    #[test]
    fn prefix_cache_preserves_results_and_is_invalidated_on_index_replacement() {
        replace_index(fixture(
            (0..100).map(|i| format!("Échantillon {i:03}.txt"))
                .chain(["Échantillon spécial.txt".into(), "Autre.txt".into()]),
        ));
        READY.store(true, Ordering::Relaxed);
        let keys = ["ech", "echa", "echantillon", "echantillon special", "echa"];
        let baseline = keys.map(|query| {
            clear_prefixes();
            lookup(query)
        });
        clear_prefixes();
        for (query, expected) in keys.into_iter().zip(&baseline) {
            assert_eq!(lookup(query), *expected, "query {query}");
        }
        assert_eq!(baseline[3][0].1, "Échantillon spécial.txt");
        assert!(PREFIXES.lock().unwrap().iter().any(|prefix| prefix.ids.len() > 2));
        let mut hits = Vec::new();
        search("echantillon", 2, || true, &mut hits);
        assert!(hits.is_empty());

        replace_index(fixture(["Sans rapport.txt".into(), "Échange nouveau.txt".into()]));
        assert!(PREFIXES.lock().unwrap().is_empty());
        assert_eq!(lookup("ech")[0].1, "Échange nouveau.txt");
        assert!(lookup("echantillon").is_empty());
        replace_index(Index::default());
        READY.store(false, Ordering::Relaxed);
    }
}
