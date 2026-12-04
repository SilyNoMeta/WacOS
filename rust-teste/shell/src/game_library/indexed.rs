use super::{
    auxiliary_directory, auxiliary_executable, folder_name, game, has_ext, hash_key, inside_file,
    json_file, normalized_title, path_key, Game, Launch, Store,
};
use serde::Deserialize;
use std::collections::{btree_map::Entry, BTreeMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const MARKERS: &[&str] = &["globalgamemanagers", "project.godot", "ProjectVersion.txt"];
const ARCHIVES: &[&str] = &["bsa", "ba2", "rpf", "wad", "rpa", "vpk", "cpk"];

pub(crate) fn indexed_candidate_name(name: &OsStr) -> bool {
    let path = Path::new(name);
    MARKERS
        .iter()
        .any(|marker| name.eq_ignore_ascii_case(marker))
        || ARCHIVES
            .iter()
            .chain(&["exe", "pck", "pak", "utoc", "uproject"])
            .any(|suffix| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(suffix))
            })
}

fn key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

fn named(path: &Path, name: &str) -> bool {
    path.file_name()
        .is_some_and(|value| value.eq_ignore_ascii_case(name))
}

fn parent_of<'a>(path: &'a Path, folder: &str) -> Option<&'a Path> {
    if named(path, folder) {
        return path.parent();
    }
    None
}

fn ignored_path(path: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .filter_map(Path::file_name)
        .any(|name| {
            let name = normalized_title(&name.to_string_lossy());
            matches!(
                name.as_str(),
                "steamapps"
                    | "nodemodules"
                    | "windowsapps"
                    | "windows"
                    | "engine"
                    | "thirdparty"
                    | "redist"
                    | "commonredist"
                    | "redistributables"
                    | "tools"
                    | "toolkits"
                    | "sdk"
                    | "editors"
                    | "templates"
                    | "samples"
                    | "examples"
                    | "testfixtures"
                    | "testdata"
                    | "backup"
                    | "backups"
                    | "savedgames"
                    | "saves"
                    | "modtools"
                    | "crashdumps"
            ) || super::client_or_tool(&name) && super::shelf_store(&name).is_none()
        })
}

fn playable_name(path: &Path) -> bool {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = normalized_title(&stem);
    !auxiliary_executable(&stem)
        && !matches!(name.as_str(), "bigscreen" | "wallpaperengine")
        && ![
            "editor",
            "editorwin64shipping",
            "benchmark",
            "devkit",
            "toolkit",
            "utility",
            "modtool",
            "assetbrowser",
            "dedicated",
            "server",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
        && ![
            "godot",
            "unityhub",
            "unitycrash",
            "unrealeditor",
            "ue4editor",
            "ue5editor",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OculusManifest {
    package_type: String,
    canonical_name: String,
    launch_file: String,
    launch_parameters: Option<String>,
}

fn oculus_launch(root: &Path) -> Option<(PathBuf, Option<String>)> {
    let library = parent_of(root.parent()?, "Software")?;
    let package = root.file_name()?.to_str()?;
    let manifest: OculusManifest =
        json_file(&library.join("Manifests").join(format!("{package}.json")))?;
    if !manifest.package_type.eq_ignore_ascii_case("APP")
        || !manifest.canonical_name.eq_ignore_ascii_case(package)
    {
        return None;
    }
    let executable =
        inside_file(root, &manifest.launch_file).filter(|path| has_ext(path, "exe"))?;
    Some((executable, manifest.launch_parameters))
}

#[derive(Default)]
struct Assets {
    files: HashSet<String>,
    unreal_projects: HashSet<String>,
    archive_roots: HashSet<String>,
    source_roots: HashSet<String>,
}

impl Assets {
    fn add(&mut self, path: &Path, parent: &Path, extension: &str) {
        match extension {
            "uproject" => self.source_roots.insert(key(parent)),
            _ if named(path, "project.godot") => self.source_roots.insert(key(parent)),
            _ if named(path, "ProjectVersion.txt") => {
                if let Some(root) = parent_of(parent, "ProjectSettings") {
                    self.source_roots.insert(key(root));
                }
                false
            }
            "pak" | "utoc" => {
                if let Some(project) =
                    parent_of(parent, "Paks").and_then(|path| parent_of(path, "Content"))
                {
                    self.unreal_projects.insert(key(project));
                }
                false
            }
            ext if ARCHIVES.contains(&ext) => {
                let root = parent_of(parent, "Data")
                    .or_else(|| parent_of(parent, "Content"))
                    .or_else(|| parent_of(parent, "game"))
                    .unwrap_or(parent);
                self.archive_roots.insert(key(root))
            }
            _ => self.files.insert(key(path)),
        };
    }

    fn in_source_tree(&self, path: &Path) -> bool {
        path.ancestors()
            .any(|ancestor| self.source_roots.contains(&key(ancestor)))
    }
}

struct Candidate {
    root: PathBuf,
    executable: PathBuf,
    name: String,
    priority: u8,
}

fn unreal_candidate(path: &Path, parent: &Path, assets: &Assets) -> Option<Candidate> {
    let stem = path.file_stem()?.to_str()?;
    let suffix = ["-win64-shipping", "-win32-shipping"]
        .into_iter()
        .find(|suffix| stem.to_ascii_lowercase().ends_with(suffix))?;
    if !named(parent, "Win64") && !named(parent, "Win32") {
        return None;
    }
    let project = parent_of(parent.parent()?, "Binaries")?;
    if !assets.unreal_projects.contains(&key(project)) {
        return None;
    }
    let title = &stem[..stem.len() - suffix.len()];
    // Both Game/Project/Binaries and Game/Binaries occur in packaged builds.
    let enclosing = project.parent()?;
    let root = if assets
        .files
        .contains(&key(&enclosing.join(format!("{title}.exe"))))
        || enclosing.join("Engine").is_dir()
    {
        enclosing
    } else {
        project
    };
    let launcher = root.join(format!("{title}.exe"));
    let executable = if assets.files.contains(&key(&launcher)) && launcher.is_file() {
        launcher
    } else {
        path.to_path_buf()
    };
    let name = if normalized_title(&folder_name(root)) == normalized_title(title) {
        folder_name(root)
    } else {
        title.to_string()
    };
    Some(Candidate {
        root: root.into(),
        executable,
        name,
        priority: 3,
    })
}

fn candidate(path: &Path, assets: &Assets) -> Option<Candidate> {
    if !playable_name(path) {
        return None;
    }
    let parent = path.parent()?;
    if let Some(game) = unreal_candidate(path, parent, assets) {
        return Some(game);
    }
    let stem = path.file_stem()?.to_str()?;
    let unity_data = parent
        .join(format!("{stem}_Data"))
        .join("globalgamemanagers");
    let matching_payload = assets.files.contains(&key(&unity_data))
        || assets.files.contains(&key(&path.with_extension("pck")));
    let root = if auxiliary_directory(&folder_name(parent)) {
        parent.parent()?
    } else {
        parent
    };
    let folder = folder_name(root);
    let title_aligned = !folder.is_empty() && normalized_title(&folder) == normalized_title(stem);
    if matching_payload || (title_aligned && assets.archive_roots.contains(&key(root))) {
        let name = if title_aligned {
            folder
        } else {
            stem.to_string()
        };
        Some(Candidate {
            root: root.into(),
            executable: path.into(),
            name,
            priority: if matching_payload { 2 } else { 1 },
        })
    } else {
        None
    }
}

pub(super) fn discover_games(
    paths: impl IntoIterator<Item = PathBuf>,
    installed: &[Game],
) -> Vec<Game> {
    let mut assets = Assets::default();
    let mut executables = Vec::new();
    for path in paths {
        let Some(parent) = path.parent() else {
            continue;
        };
        if ignored_path(&path) {
            continue;
        }
        let extension = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        assets.add(&path, parent, &extension);
        if extension == "exe" {
            executables.push(path);
        }
    }
    let known: HashSet<_> = installed
        .iter()
        .map(|game| key(&game.install_dir))
        .collect();
    let mut found: BTreeMap<_, Candidate> = BTreeMap::new();
    for path in executables {
        let Some(candidate) = candidate(&path, &assets) else {
            continue;
        };
        if assets.in_source_tree(&path)
            || !candidate.executable.is_file()
            || candidate
                .root
                .ancestors()
                .any(|ancestor| known.contains(&key(ancestor)))
        {
            continue;
        }
        match found.entry(path_key(&candidate.root)) {
            Entry::Vacant(entry) => {
                entry.insert(candidate);
            }
            Entry::Occupied(mut entry) => {
                let best = entry.get();
                if (candidate.priority, &candidate.executable) > (best.priority, &best.executable) {
                    entry.insert(candidate);
                }
            }
        }
    }
    found
        .into_iter()
        .map(|(root, candidate)| {
            let (executable, arguments) =
                oculus_launch(&candidate.root).unwrap_or((candidate.executable, None));
            let mut found = game(
                Store::Local,
                &hash_key(&root),
                candidate.name,
                candidate.root,
                Launch::Executable(executable.clone()),
                Some(executable),
            );
            found.arguments = arguments;
            found
        })
        .collect()
}
