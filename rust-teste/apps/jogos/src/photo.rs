use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Entry {
    name: String,
    folder: PathBuf,
    art: PathBuf,
    hero: Option<PathBuf>,
    description: Option<String>,
    store: Option<String>,
}

#[derive(Deserialize)]
struct Fixture {
    games: Vec<Entry>,
    selected: Option<usize>,
    settings: Option<bool>,
    details: Option<bool>,
    rtx: Option<bool>,
    verified: Option<Vec<usize>>,
}

pub(super) fn requested_size() -> Option<(i32, i32)> {
    if !app2d::modo_foto() {
        return None;
    }
    if arg_valor("--foto-dpi").as_deref() == Some("96") {
        use comum::windows::Win32::UI::HiDpi::*;
        unsafe {
            let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_UNAWARE);
        }
    }
    let size = arg_valor("--foto-size")?;
    let (w, h) = size.split_once('x')?;
    let width: i32 = w.parse().ok()?;
    let height: i32 = h.parse().ok()?;
    Some((width.clamp(620, 1600), height.clamp(410, 950)))
}

pub(super) fn configure() -> bool {
    let Some(path) = arg_valor("--foto-fixture") else {
        return false;
    };
    let Some(fixture) = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Fixture>(&bytes).ok())
    else {
        return false;
    };
    let a = state();
    a.prefs = Preferences::default();
    a.games = fixture
        .games
        .into_iter()
        .enumerate()
        .map(|(index, game)| {
            let store = match game.store.as_deref() {
                Some("Steam") => Store::Steam,
                Some("GOG") => Store::Gog,
                Some("Epic Games") => Store::Epic,
                _ => Store::Local,
            };
            Game {
                id: index.to_string(),
                name: game.name,
                store,
                install_dir: game.folder,
                launch: library::Launch::Unavailable,
                executable: None,
                art: Some(game.art),
                hero: game.hero,
                description: game.description,
                steam_appid: None,
            }
        })
        .collect();
    a.selected = fixture.selected.map(|index| index.to_string());
    a.settings = fixture.settings.unwrap_or(false);
    if fixture.rtx.unwrap_or(false) {
        let mut engine = encore::Encore::default();
        engine.rtx = true;
        engine.gui = Some(PathBuf::from("RTX Encore Hub.exe"));
        a.encore = Some(engine);
        a.prefs.encore_enabled = true;
        a.installed = fixture
            .verified
            .unwrap_or_default()
            .into_iter()
            .map(|index| (index.to_string(), encore::InstallKind::Hub))
            .collect();
    }
    recount();
    state().details = fixture.details.unwrap_or(false);
    true
}
