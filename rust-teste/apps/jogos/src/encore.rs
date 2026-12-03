use std::ffi::{c_void, OsStr};
use std::fs;
use std::io::{self, Read};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use comum::windows::core::{w, PCWSTR};
use comum::windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
};
use comum::windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use comum::windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::library::{self, Game};

pub const RELEASES: &str = "https://github.com/SilyNoMeta/rtx-encore-hub/releases/latest";
const GUI: &str = "rtx-encore-hub.exe";
const CONSOLE: &str = "encorehub.exe";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, Default)]
pub struct Encore {
    pub rtx: bool,
    pub gui: Option<PathBuf>,
    pub cli: Option<PathBuf>,
    state_roots: Vec<PathBuf>,
}

pub type Availability = Encore;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    Hub,
    Manual,
}

#[derive(Clone, Debug)]
pub struct InstallPreview {
    pub game_name: String,
    pub game_path: PathBuf,
    pub summary: String,
    cli: PathBuf,
    cli_digest: String,
}

impl Encore {
    pub fn detect() -> Self {
        Self::with_path(None)
    }

    pub fn with_path(configured: Option<&Path>) -> Self {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let mut roots = Vec::new();
        let mut state_roots = Vec::new();
        let configured = configured.filter(|p| p.is_absolute());
        if let Some(configured) = configured {
            if configured.is_file() {
                if let Some(dir) = configured.parent() {
                    roots.push(dir.to_path_buf());
                }
            } else if configured.is_dir() {
                roots.push(configured.to_path_buf());
            }
        }
        if let Some(path) = registered_hub() {
            roots.push(path);
        }
        if let Some(local) = &local {
            roots.extend([
                local.join(r"Programs\RTX Encore Hub"),
                local.join("RTX Encore Hub"),
            ]);
            state_roots.push(local.join("EncoreHub"));
        }
        if let Some(home) = std::env::var_os("ENCOREHUB_HOME")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
        {
            if home.is_absolute() {
                state_roots.insert(0, home);
            }
        }
        let gui = find_binary(&roots, GUI);
        let cli = find_binary(&roots, CONSOLE);
        for dir in &roots {
            if dir.join("portable.txt").is_file()
                && (dir.join(GUI).is_file() || dir.join(CONSOLE).is_file())
            {
                let state = dir.join("data");
                if !state_roots.contains(&state) {
                    state_roots.push(state);
                }
            }
        }
        Self {
            rtx: has_rtx(),
            gui,
            cli,
            state_roots,
        }
    }

    pub fn installation(&self, game: &Game) -> Option<InstallKind> {
        let path = fs::canonicalize(&game.install_dir).ok()?;
        if self
            .state_roots
            .iter()
            .any(|root| verified_install(root, &path))
        {
            return Some(InstallKind::Hub);
        }
        let executable = fs::canonicalize(game.executable.as_ref()?).ok()?;
        manual_install(&path, &executable, verified_release_proxy).then_some(InstallKind::Manual)
    }

    pub fn preview(&self, game: &Game) -> Result<InstallPreview, String> {
        let cli = self.cli.as_ref().filter(|_| self.rtx)
            .ok_or_else(|| comum::tr("O Hub Encore precisa de uma GPU RTX e de uma interface de linha de comando compatível."))?;
        let game_path = exact_directory(&game.install_dir)?;
        let cli_digest = digest(cli).map_err(|e| e.to_string())?;
        let summary = run_setup(cli, &game_path, false)?;
        if summary.trim().is_empty() {
            return Err(comum::tr(
                "O Hub Encore não apresentou um plano de instalação.",
            ));
        }
        Ok(InstallPreview {
            game_name: game.name.clone(),
            game_path,
            summary,
            cli: cli.clone(),
            cli_digest,
        })
    }

    pub fn apply(&self, preview: &InstallPreview) -> Result<String, String> {
        if !self.rtx
            || self.cli.as_ref() != Some(&preview.cli)
            || digest(&preview.cli).ok().as_deref() != Some(&preview.cli_digest)
            || exact_directory(&preview.game_path).ok().as_ref() != Some(&preview.game_path)
        {
            return Err(comum::tr(
                "O local do jogo ou o Hub Encore mudou. Abra uma nova prévia.",
            ));
        }
        let current = run_setup(&preview.cli, &preview.game_path, false)?;
        if current != preview.summary {
            return Err(comum::tr(
                "O plano do Hub Encore mudou. Abra uma nova prévia.",
            ));
        }
        // A autenticação, os downloads e a transação continuam no Hub.
        // Não enviamos nem aceitação de risco de anti-cheat nem elevação automática.
        run_setup(&preview.cli, &preview.game_path, true)
    }

    pub fn open_hub(&self) -> Result<(), String> {
        if let Some(gui) = &self.gui {
            Command::new(gui)
                .current_dir(gui.parent().unwrap_or_else(|| Path::new(".")))
                .spawn()
                .map(|_| ())
                .map_err(|e| e.to_string())
        } else {
            library::shell_open(OsStr::new(RELEASES))
        }
    }

    pub fn open_hub_for_game(&self, game: &Game) -> Result<(), String> {
        exact_directory(&game.install_dir)?;
        self.open_hub()
    }
}

pub fn availability() -> Availability {
    Encore::detect()
}

fn find_binary(roots: &[PathBuf], file: &str) -> Option<PathBuf> {
    roots
        .iter()
        .map(|root| root.join(file))
        .find(|path| path.is_file())
}

fn registered_hub() -> Option<PathBuf> {
    let paths = [
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\RTX Encore Hub",
        r"Software\cavrn\RTX Encore Hub",
    ];
    paths.iter().find_map(|sub| {
        let key = comum::wz(sub);
        ["InstallLocation", "InstallDir", ""]
            .iter()
            .find_map(|field| {
                let field = comum::wz(field);
                let mut buffer = vec![0u16; 32_768];
                let mut bytes = (buffer.len() * 2) as u32;
                let result = unsafe {
                    RegGetValueW(
                        HKEY_CURRENT_USER,
                        PCWSTR(key.as_ptr()),
                        PCWSTR(field.as_ptr()),
                        RRF_RT_REG_SZ,
                        None,
                        Some(buffer.as_mut_ptr().cast()),
                        Some(&mut bytes),
                    )
                };
                if result.0 != 0 {
                    return None;
                }
                let path = PathBuf::from(comum::from_w(&buffer).trim_matches('"'));
                (path.is_absolute() && path.join(GUI).is_file()).then_some(path)
            })
    })
}

fn has_rtx() -> bool {
    unsafe {
        let Ok(factory): Result<IDXGIFactory1, _> = CreateDXGIFactory1() else {
            return false;
        };
        (0..64)
            .map_while(|i| factory.EnumAdapters1(i).ok())
            .any(|gpu| {
                gpu.GetDesc1().is_ok_and(|desc| {
                    desc.VendorId == 0x10de
                        && desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0
                        && comum::from_w(&desc.Description)
                            .split_whitespace()
                            .any(|part| part.eq_ignore_ascii_case("RTX"))
                })
            })
    }
}

fn exact_directory(path: &Path) -> Result<PathBuf, String> {
    let canonical = fs::canonicalize(path).map_err(|e| e.to_string())?;
    if !canonical.is_dir() {
        return Err(comum::tr(
            "O local do jogo ou o Hub Encore mudou. Abra uma nova prévia.",
        ));
    }
    // O argumento é sempre um caminho existente. O Hub nunca cai na busca parcial por nome.
    let native = canonical.to_string_lossy();
    if let Some(remainder) = native.strip_prefix(r"\\?\UNC\") {
        Ok(PathBuf::from(format!(r"\\{remainder}")))
    } else if let Some(remainder) = native.strip_prefix(r"\\?\") {
        Ok(PathBuf::from(remainder))
    } else {
        Ok(canonical)
    }
}

fn run_setup(cli: &Path, game: &Path, apply: bool) -> Result<String, String> {
    let mut command = Command::new(cli);
    command
        .arg("setup")
        .arg(game)
        .arg("--mod")
        .creation_flags(CREATE_NO_WINDOW)
        .env_remove("ENCOREHUB_TEST_KILL_AFTER_STEP");
    if let Some(dir) = cli.parent() {
        command.current_dir(dir);
    }
    if apply {
        command.arg("--apply");
    }
    let output = command.output().map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let report = [stdout.trim(), stderr.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if output.status.success() {
        Ok(report)
    } else if report.is_empty() {
        Err(comum::tr(
            "O Hub Encore não apresentou um plano de instalação.",
        ))
    } else {
        Err(report)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Manifest {
    game_directory: PathBuf,
    entries: Vec<InstalledFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InstalledFile {
    relative_target: PathBuf,
    installed_sha256: String,
    #[serde(default)]
    user_data: bool,
    #[serde(default)]
    removed: bool,
}

fn verified_install(root: &Path, install_dir: &Path) -> bool {
    let Ok(states) = fs::read_dir(root.join("games")) else {
        return false;
    };
    states.filter_map(Result::ok).take(4_000).any(|entry| {
        let state = entry.path();
        if !state.is_dir() || state.join("pending.json").exists() {
            return false;
        }
        let manifest = read_manifest(&state.join("manifest.json"));
        manifest
            .is_some_and(|manifest| manifest_matches(&manifest, install_dir, &is_encore_product))
    })
}

// Names and locations from the official manual installation guide.
const PROXY_NAMES: &[&str] = &[
    "version.dll",
    "dinput8.dll",
    "winmm.dll",
    "dxgi.dll",
    "d3d9.dll",
    "d3d10.dll",
    "d3d11.dll",
    "d3d12.dll",
    "dsound.dll",
    "wininet.dll",
    "winhttp.dll",
    "binkw64.dll",
    "bink2w64.dll",
    "xinput1_1.dll",
    "xinput1_2.dll",
    "xinput1_3.dll",
    "xinput1_4.dll",
    "xinput9_1_0.dll",
    "xinputuap.dll",
];

fn manual_install(root: &Path, executable: &Path, check: impl Fn(&Path, &str) -> bool) -> bool {
    if !executable.is_file() || !under(executable, root) {
        return false;
    }
    let Some(directory) = executable.parent() else {
        return false;
    };
    if directory
        .ancestors()
        .take_while(|path| !same_path(path, root))
        .any(|path| {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            name.split(|c: char| !c.is_ascii_alphanumeric())
                .any(|part| matches!(part, "backup" | "backups" | "bak" | "archive" | "original"))
        })
    {
        return false;
    }

    let candidate = |parent: &Path, name: &str| {
        let path = parent.join(name);
        fs::canonicalize(&path).is_ok_and(|target| {
            target.is_file() && same_path(&target, &path) && check(&target, name)
        })
    };
    PROXY_NAMES.iter().any(|name| candidate(directory, name))
        || ["plugins", "scripts"]
            .into_iter()
            .any(|folder| candidate(&directory.join(folder), "rtx-encore.asi"))
}

fn verified_release_proxy(path: &Path, name: &str) -> bool {
    // Official v2.5.1 archive SHA-256:
    // 89bd4fa597276bb9c36a89f8bfad704d581cb8aa577ad1e6b47777933f151552
    // https://github.com/SilyNoMeta/rtx-encore/releases/tag/v2.5.1
    const UNIVERSAL: (u64, &str) = (
        47_321_600,
        "7701f6aec1561efada29e64aaedc9a7bf01721d481f29d333df0b682922b9758",
    );
    let alternative = match name {
        "dinput8.dll" => Some((
            47_079_936,
            "e7c64aae14e1efc44f3546176c47e88cd78f6fef8226711a658044a23b4d81d1",
        )),
        "dxgi.dll" => Some((
            47_080_448,
            "e8b44aebbab4d9c10a99ec0c69e099d54005260084b1456d376b72a81edc1ecc",
        )),
        "rtx-encore.asi" => Some((
            47_073_792,
            "69bba7074c6926269c10833547b5674db3e88f43ea997384892bd41d9d4709dd",
        )),
        "version.dll" => Some((
            47_079_936,
            "3a314b7614d994409a9dcb94ca40bb02fa3ad8e5489daf2b9f5150c0d8d5f35d",
        )),
        "winmm.dll" => Some((
            47_084_544,
            "2024a049e37fcc09e2172079a6f0ae1d1825d5d90167b60b717b683b46c51b08",
        )),
        _ => None,
    };
    let Ok(meta) = path.metadata() else {
        return false;
    };
    let expected = [
        PROXY_NAMES.contains(&name).then_some(UNIVERSAL),
        alternative,
    ]
    .into_iter()
    .flatten()
    .find(|&(size, _)| size == meta.len());
    expected.is_some_and(|(_, sha)| {
        is_encore_product(path) && digest(path).is_ok_and(|actual| actual == sha)
    })
}

fn read_manifest(path: &Path) -> Option<Manifest> {
    let mut data = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(4_194_305)
        .read_to_end(&mut data)
        .ok()?;
    if data.len() > 4_194_304 {
        return None;
    }
    serde_json::from_slice(data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&data)).ok()
}

fn manifest_matches(
    manifest: &Manifest,
    install_dir: &Path,
    product: &impl Fn(&Path) -> bool,
) -> bool {
    if !fs::canonicalize(&manifest.game_directory).is_ok_and(|game| same_path(&game, install_dir)) {
        return false;
    }
    manifest.entries.iter().any(|file| {
        if file.removed
            || file.user_data
            || file.installed_sha256.len() != 64
            || !file.installed_sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || !file
                .relative_target
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
            || !file.relative_target.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("dll") || ext.eq_ignore_ascii_case("asi")
            })
        {
            return false;
        }
        let path = install_dir.join(&file.relative_target);
        let Ok(target) = fs::canonicalize(&path) else {
            return false;
        };
        under(&target, install_dir)
            && product(&target)
            && digest(&target).is_ok_and(|hash| hash.eq_ignore_ascii_case(&file.installed_sha256))
    })
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

fn under(path: &Path, parent: &Path) -> bool {
    path.ancestors().skip(1).any(|p| same_path(p, parent))
}

fn digest(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    if file.metadata()?.len() > 512 * 1024 * 1024 {
        return Err(io::Error::other("File too large to verify"));
    }
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

fn is_encore_product(path: &Path) -> bool {
    let utf16: Vec<_> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let n = GetFileVersionInfoSizeW(PCWSTR(utf16.as_ptr()), None);
        if n == 0 || n > 1024 * 1024 {
            return false;
        }
        let mut bytes = vec![0u8; n as usize];
        if GetFileVersionInfoW(PCWSTR(utf16.as_ptr()), 0, n, bytes.as_mut_ptr().cast()).is_err() {
            return false;
        }
        let mut data = std::ptr::null_mut::<c_void>();
        let mut size = 0;
        let query = |key, data: &mut *mut c_void, size: &mut u32| {
            VerQueryValueW(bytes.as_ptr().cast(), key, data, size).as_bool() && !data.is_null()
        };
        let translations =
            if query(w!("\\VarFileInfo\\Translation"), &mut data, &mut size) && size >= 4 {
                let values = std::slice::from_raw_parts(data.cast::<u16>(), (size / 2) as usize);
                values
                    .chunks_exact(2)
                    .map(|p| (p[0], p[1]))
                    .collect::<Vec<_>>()
            } else {
                vec![(0x0409, 0x04b0), (0x0409, 0x04e4)]
            };
        translations.iter().any(|(lang, page)| {
            let key = comum::wz(&format!(
                "\\StringFileInfo\\{lang:04x}{page:04x}\\ProductName"
            ));
            if !query(PCWSTR(key.as_ptr()), &mut data, &mut size) || !(2..=256).contains(&size) {
                return false;
            }
            comum::from_w(std::slice::from_raw_parts(
                data.cast::<u16>(),
                size as usize,
            ))
            .trim()
            .eq_ignore_ascii_case("RTX Encore")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::fixture::Tree;

    #[test]
    fn installed_badge_requires_exact_directory_matching_digest_and_product_identity() {
        let tree = Tree::new();
        tree.write("Game/bin/version.dll", "example proxy bytes");
        tree.write("Elsewhere/dxgi.dll", "example proxy bytes");
        let game_dir = fs::canonicalize(tree.path("Game")).unwrap();
        let hash = digest(&tree.path("Game/bin/version.dll")).unwrap();
        let manifest = |target: &str, hash: &str| Manifest {
            game_directory: tree.path("Game"),
            entries: vec![InstalledFile {
                relative_target: PathBuf::from(target),
                installed_sha256: hash.to_owned(),
                user_data: false,
                removed: false,
            }],
        };
        assert!(!manifest_matches(
            &manifest("bin/version.dll", &hash),
            &game_dir,
            &is_encore_product
        ));
        assert!(manifest_matches(
            &manifest("bin/version.dll", &hash),
            &game_dir,
            &|_| true
        ));
        assert!(!manifest_matches(
            &manifest("../Elsewhere/dxgi.dll", &hash),
            &game_dir,
            &|_| true
        ));
        assert!(!manifest_matches(
            &manifest("bin/version.dll", &"f".repeat(64)),
            &game_dir,
            &|_| true
        ));
        let other_dir = fs::canonicalize(tree.path("Elsewhere")).unwrap();
        assert!(!manifest_matches(
            &manifest("dxgi.dll", &hash),
            &other_dir,
            &|_| true
        ));
    }

    #[test]
    fn manual_install_requires_a_supported_name_in_the_actual_game_executable_layout() {
        let tree = Tree::new();
        tree.write("Game/bin/Game.exe", "game");
        tree.write("Game/backup/version.dll", "approved");
        tree.write("Game/bin/nvngx_dlss.dll", "approved");
        tree.write("Game/bin/rtx-encore.dll", "approved");
        tree.write("Game/bin/version.dll.old", "approved");
        let game = fs::canonicalize(tree.path("Game")).unwrap();
        let executable = fs::canonicalize(tree.path("Game/bin/Game.exe")).unwrap();
        let known =
            |path: &Path, _name: &str| fs::read(path).is_ok_and(|bytes| bytes == b"approved");
        assert!(!manual_install(&game, &executable, known));
        tree.write("Game/bin/version.dll", "ordinary DLL");
        assert!(!manual_install(&game, &executable, known));
        tree.write("Game/bin/plugins/rtx-encore.asi", "approved");
        assert!(manual_install(&game, &executable, known));
        assert!(!manual_install(&game, &executable, verified_release_proxy));
        tree.write("Game/backup/Game.exe", "game");
        let backup = fs::canonicalize(tree.path("Game/backup/Game.exe")).unwrap();
        assert!(!manual_install(&game, &backup, known));
    }

    #[test]
    fn manifest_field_names_match_installed_and_portable_hub_state() {
        let tree = Tree::new();
        let json = serde_json::json!({
            "GameDirectory": tree.path("Game"),
            "Entries": [{ "RelativeTarget": "bin/version.dll", "InstalledSha256": "a".repeat(64), "Removed": true }]
        });
        tree.write("data/games/steam-620/manifest.json", json.to_string());
        let manifest = read_manifest(&tree.path("data/games/steam-620/manifest.json")).unwrap();
        assert_eq!(manifest.game_directory, tree.path("Game"));
        assert!(manifest.entries[0].removed);
    }
}
