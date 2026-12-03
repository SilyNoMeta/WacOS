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
#[serde(rename_all = "snake_case")]
enum FixturePage {
    Home,
    Library,
}

#[derive(Deserialize)]
struct Fixture {
    games: Vec<Entry>,
    page: Option<FixturePage>,
    selected: Option<usize>,
    details: Option<bool>,
    #[serde(default)]
    recently_played: Vec<usize>,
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
    a.page = match fixture.page {
        Some(FixturePage::Home) => Page::Home,
        Some(FixturePage::Library) | None => Page::Library,
    };
    a.prefs.recently_played = fixture
        .recently_played
        .into_iter()
        .filter_map(|index| a.games.get(index).map(|game| game.id.clone()))
        .collect();
    recount();
    state().details = fixture.details.unwrap_or(false) && selected().is_some();
    true
}
