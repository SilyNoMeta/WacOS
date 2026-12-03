#![windows_subsystem = "windows"]

mod encore;
mod library;
mod photo;
mod view;

use comum::app2d::{self, invalidate};
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Gdi::HDC;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::*;
use library::{Game, Metadata, Preferences, Store};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};

const POLL: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Library,
    Favorites,
    Sources,
}

#[derive(Clone, PartialEq, Eq)]
enum Action {
    Page(Page),
    Search,
    SourceFilter,
    AddFolder,
    AddFirstFolder,
    RemoveFolder(usize),
    Refresh,
    Settings,
    CloseOverlay,
    Select(String),
    GameMenu(String),
    Favorite,
    Play,
    Folder,
    Back,
    ToggleEncore,
    ToggleChips,
    OpenEncore,
    ChooseEncore,
    PrepareEncore,
}

enum Update {
    Scan(u64, Vec<Game>),
    Art(String, Metadata),
    Encore(encore::Availability),
    EncoreInstalled(u64, HashMap<String, encore::InstallKind>),
    EncorePrepared(std::result::Result<encore::InstallPreview, String>),
    EncoreApplied(std::result::Result<String, String>),
}

struct State {
    games: Vec<Game>,
    page: Page,
    filter: Option<Store>,
    selected: Option<String>,
    search: String,
    scroll: f32,
    detail_scroll: f32,
    details: bool,
    settings: bool,
    matches: Vec<String>,
    prefs: Preferences,
    revision: u64,
    busy: bool,
    requested: HashSet<String>,
    updates: Receiver<Update>,
    send: Sender<Update>,
    artwork: Sender<Game>,
    points: Vec<(RectF, Action)>,
    hover: Option<Action>,
    focused: Option<Action>,
    view: view::Resources,
    encore: Option<encore::Encore>,
    installed: HashMap<String, encore::InstallKind>,
    encore_busy: bool,
}

static APP: Global<Option<State>> = Global::new(None);

fn state() -> &'static mut State {
    APP.get().as_mut().expect("Jeux state")
}

fn t(pt: &str, en: &str, fr: &str) -> String {
    if idioma::current() == idioma::FR {
        fr.to_owned()
    } else {
        tr_pick(pt, en)
    }
}

fn title() -> String {
    t("Jogos", "Games", "Jeux")
}

fn selected() -> Option<Game> {
    let a = state();
    a.games
        .iter()
        .find(|g| Some(&g.id) == a.selected.as_ref())
        .cloned()
}

fn visible() -> Vec<Game> {
    let a = state();
    let query = a.search.trim().to_lowercase();
    a.games
        .iter()
        .filter(|g| {
            (a.page != Page::Favorites || a.prefs.favorites.contains(&g.id))
                && a.filter.is_none_or(|store| store == g.store)
                && (query.is_empty() || g.name.to_lowercase().contains(&query))
        })
        .cloned()
        .collect()
}

fn recount() {
    let games = visible();
    let a = state();
    if !games.iter().any(|g| Some(&g.id) == a.selected.as_ref()) {
        a.selected = games.first().map(|g| g.id.clone());
        a.details = false;
        a.detail_scroll = 0.0;
    }
    a.matches = games.into_iter().map(|g| g.id).collect();
}

fn rescan() {
    if app2d::modo_foto() {
        return;
    }
    let a = state();
    a.revision += 1;
    let (revision, folders, send) = (a.revision, a.prefs.manual_folders.clone(), a.send.clone());
    a.busy = true;
    std::thread::spawn(move || {
        let _ = send.send(Update::Scan(revision, library::scan(&folders)));
    });
    invalidate();
}

fn request_art(game: &Game) {
    if app2d::modo_foto() || !state().requested.insert(game.id.clone()) {
        return;
    }
    let _ = state().artwork.send(game.clone());
}

fn update() {
    let mut dirty = false;
    while let Ok(update) = state().updates.try_recv() {
        match update {
            Update::Scan(revision, mut games) if state().revision == revision => {
                let a = state();
                for game in &mut games {
                    if let Some(old) = a.games.iter().find(|g| g.id == game.id) {
                        game.art = game.art.take().or_else(|| old.art.clone());
                        game.hero = game.hero.take().or_else(|| old.hero.clone());
                        game.description =
                            game.description.take().or_else(|| old.description.clone());
                    }
                }
                a.games = games;
                a.busy = false;
                recount();
                verify_encore();
                dirty = true;
            }
            Update::Art(id, art) => {
                if let Some(game) = state().games.iter_mut().find(|g| g.id == id) {
                    game.art = art.art.or(game.art.take());
                    game.hero = art.hero.or(game.hero.take());
                    game.description = art.description.or(game.description.take());
                    dirty = true;
                }
            }
            Update::Encore(available) => {
                state().encore = Some(available);
                verify_encore();
                dirty = true;
            }
            Update::EncoreInstalled(revision, installed) if state().revision == revision => {
                state().installed = installed;
                dirty = true;
            }
            Update::EncorePrepared(result) => {
                state().encore_busy = false;
                match result {
                    Ok(preview) => {
                        let dialog = format!("{}\n\n{}", preview.game_name, preview.summary);
                        if app2d::message_box(
                            &dialog,
                            &t(
                                "Preparar com RTX Encore",
                                "Prepare with RTX Encore",
                                "Préparer avec RTX Encore",
                            ),
                            MB_OKCANCEL | MB_ICONINFORMATION,
                        ) == IDOK
                        {
                            if let Some(engine) = state().encore.clone() {
                                state().encore_busy = true;
                                let send = state().send.clone();
                                std::thread::spawn(move || {
                                    let _ =
                                        send.send(Update::EncoreApplied(engine.apply(&preview)));
                                });
                            }
                        }
                    }
                    Err(error) => {
                        app2d::message_box(&error, "RTX Encore", MB_OK | MB_ICONERROR);
                    }
                }
                dirty = true;
            }
            Update::EncoreApplied(result) => {
                state().encore_busy = false;
                match result {
                    Ok(message) => {
                        app2d::message_box(&message, "RTX Encore", MB_OK | MB_ICONINFORMATION);
                        verify_encore();
                    }
                    Err(error) => {
                        app2d::message_box(&error, "RTX Encore", MB_OK | MB_ICONERROR);
                    }
                }
                dirty = true;
            }
            _ => {}
        }
    }
    if dirty {
        invalidate();
    }
}

fn probe_encore() {
    let a = state();
    let (send, hub) = (a.send.clone(), a.prefs.encore_hub.clone());
    std::thread::spawn(move || {
        let available = hub
            .as_deref()
            .map(|path| encore::Encore::with_path(Some(path)))
            .unwrap_or_else(encore::availability);
        let _ = send.send(Update::Encore(available));
    });
}

fn verify_encore() {
    let a = state();
    let Some(engine) = a.encore.clone().filter(|e| e.rtx && a.prefs.encore_enabled) else {
        return;
    };
    let (games, revision, send) = (a.games.clone(), a.revision, a.send.clone());
    std::thread::spawn(move || {
        let installed = games
            .into_iter()
            .filter_map(|game| engine.installation(&game).map(|kind| (game.id, kind)))
            .collect();
        let _ = send.send(Update::EncoreInstalled(revision, installed));
    });
}

fn reset_scroll() {
    let a = state();
    a.scroll = 0.0;
    a.detail_scroll = 0.0;
    recount();
}

fn persist() {
    if let Err(error) = library::save_preferences(&state().prefs) {
        let context = t(
            "Não foi possível salvar as preferências.",
            "Couldn’t save preferences.",
            "Impossible d’enregistrer les préférences.",
        );
        app2d::message_box(
            &format!("{context}\n\n{error}"),
            &title(),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn favorite(id: &str) {
    let a = state();
    if !a.prefs.favorites.remove(id) {
        a.prefs.favorites.insert(id.to_owned());
    }
    persist();
    recount();
}

fn show_folder(game: &Game) {
    if library::open_folder(game).is_err() {
        let context = t(
            "Não foi possível abrir o local de instalação.",
            "Couldn’t open the installation folder.",
            "Impossible d’ouvrir le dossier d’installation.",
        );
        app2d::message_box(
            &format!("{context}\n\n{}", game.install_dir.display()),
            &title(),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn launch(game: &Game) {
    if let Err(error) = library::launch(game) {
        let context = t(
            "Não foi possível iniciar o jogo",
            "Couldn’t start the game",
            "Impossible de lancer le jeu",
        );
        app2d::message_box(
            &format!("{context} « {} ».\n\n{error}", game.name),
            &title(),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn popup(bounds: RectF, options: &[(usize, String, bool)]) -> i32 {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return 0;
        };
        for (id, label, check) in options {
            app2d::append_menu(
                menu,
                if *check { MF_CHECKED } else { MF_STRING },
                *id,
                label,
            );
        }
        let sc = app2d::sc();
        let p = app2d::to_screen(
            app2d::wnd(),
            (bounds.left * sc).round() as i32,
            (bounds.bottom * sc).round() as i32,
        );
        let result = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY,
            p.x,
            p.y,
            0,
            app2d::wnd(),
            None,
        )
        .0;
        let _ = DestroyMenu(menu);
        result
    }
}

fn dispatch(action: Action, bounds: RectF) {
    match action {
        Action::Page(page) => {
            if !app2d::s().field.h.is_invalid() {
                app2d::field_close();
            }
            let a = state();
            a.page = page;
            a.details = false;
            reset_scroll();
        }
        Action::Search => {
            if state().page == Page::Sources {
                state().page = Page::Library;
                reset_scroll();
            }
            let search = state().search.clone();
            app2d::field_open(
                rf(
                    bounds.left + 33.0,
                    bounds.top + 2.0,
                    bounds.right - 9.0,
                    bounds.bottom - 2.0,
                ),
                &search,
                14.0,
                false,
                |text, key| {
                    if key != i32::from(VK_ESCAPE.0) {
                        state().search = text;
                        reset_scroll();
                    }
                    invalidate();
                },
            );
        }
        Action::SourceFilter => {
            let stores = [
                Store::Steam,
                Store::Gog,
                Store::Epic,
                Store::Ubisoft,
                Store::Xbox,
                Store::Ea,
                Store::Local,
            ];
            let mut rows = vec![(
                1,
                t("Neste PC", "On this PC", "Sur ce PC"),
                state().filter.is_none(),
            )];
            rows.extend(stores.iter().enumerate().map(|(i, &store)| {
                (
                    i + 2,
                    view::store_label(store),
                    state().filter == Some(store),
                )
            }));
            let choice = popup(bounds, &rows);
            if choice != 0 {
                state().filter = stores.get((choice as usize).wrapping_sub(2)).copied();
                reset_scroll();
            }
        }
        Action::AddFolder | Action::AddFirstFolder => {
            if let Some(folder) = capture_destination::pick_folder(
                app2d::wnd(),
                state().prefs.manual_folders.last().map(PathBuf::as_path),
            ) {
                if !state().prefs.manual_folders.contains(&folder) {
                    state().prefs.manual_folders.push(folder);
                    persist();
                }
                rescan();
            }
        }
        Action::RemoveFolder(index) => {
            if index < state().prefs.manual_folders.len() {
                state().prefs.manual_folders.remove(index);
                persist();
                rescan();
            }
        }
        Action::Refresh => rescan(),
        Action::Settings => state().settings = true,
        Action::CloseOverlay => state().settings = false,
        Action::Select(id) => {
            let a = state();
            a.selected = Some(id);
            a.details = true;
            a.detail_scroll = 0.0;
        }
        Action::GameMenu(id) => {
            let favorite = state().prefs.favorites.contains(&id);
            if let Some(game) = state().games.iter().find(|g| g.id == id).cloned() {
                let label = if favorite {
                    t(
                        "Remover dos favoritos",
                        "Remove from Favorites",
                        "Retirer des favoris",
                    )
                } else {
                    t(
                        "Adicionar aos favoritos",
                        "Add to Favorites",
                        "Ajouter aux favoris",
                    )
                };
                match popup(
                    bounds,
                    &[
                        (1, t("Jogar", "Play", "Jouer"), false),
                        (2, label, favorite),
                        (
                            3,
                            t("Abrir pasta", "Open folder", "Ouvrir le dossier"),
                            false,
                        ),
                        (
                            4,
                            t("Mostrar detalhes", "Show details", "Afficher la fiche"),
                            false,
                        ),
                    ],
                ) {
                    1 => launch(&game),
                    2 => self::favorite(&id),
                    3 => show_folder(&game),
                    4 => dispatch(Action::Select(id), bounds),
                    _ => {}
                }
            }
        }
        Action::Favorite => {
            if let Some(game) = selected() {
                favorite(&game.id);
            }
        }
        Action::Play => {
            if let Some(game) = selected() {
                launch(&game);
            }
        }
        Action::Folder => {
            if let Some(game) = selected() {
                show_folder(&game);
            }
        }
        Action::Back => state().details = false,
        Action::ToggleEncore => {
            state().prefs.encore_enabled = !state().prefs.encore_enabled;
            persist();
            verify_encore();
        }
        Action::ToggleChips => {
            state().prefs.encore_chips = !state().prefs.encore_chips;
            persist();
        }
        Action::OpenEncore => {
            if let Some(available) = state().encore.clone() {
                if let Err(error) = available.open_hub() {
                    app2d::message_box(&error, "RTX Encore", MB_OK | MB_ICONERROR);
                }
            }
        }
        Action::ChooseEncore => {
            let filters = [
                ("RTX Encore Hub", "rtx-encore-hub.exe;encorehub.exe"),
                ("EXE", "*.exe"),
            ];
            if let Some(path) = app2d::pick_file(false, &filters, None, None).map(PathBuf::from) {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase();
                if matches!(name.as_str(), "rtx-encore-hub.exe" | "encorehub.exe") {
                    state().prefs.encore_hub = Some(path);
                    persist();
                    probe_encore();
                } else {
                    app2d::message_box(
                        &t(
                            "Escolha o executável oficial do RTX Encore Hub.",
                            "Choose the official RTX Encore Hub executable.",
                            "Sélectionnez l’exécutable officiel de RTX Encore Hub.",
                        ),
                        "RTX Encore",
                        MB_OK | MB_ICONERROR,
                    );
                }
            }
        }
        Action::PrepareEncore => {
            if state().encore_busy {
                return;
            }
            if let (Some(engine), Some(game)) = (state().encore.clone(), selected()) {
                if engine.cli.is_none() {
                    if let Err(error) = engine.open_hub_for_game(&game) {
                        app2d::message_box(&error, "RTX Encore", MB_OK | MB_ICONERROR);
                    }
                } else {
                    state().encore_busy = true;
                    let send = state().send.clone();
                    std::thread::spawn(move || {
                        let _ = send.send(Update::EncorePrepared(engine.preview(&game)));
                    });
                }
            }
        }
    }
    invalidate();
}

fn hit(x: f32, y: f32) -> Option<(RectF, Action)> {
    state()
        .points
        .iter()
        .rev()
        .find(|(r, _)| in_rect(r, x, y))
        .cloned()
}

fn scroll(delta: f32, x: f32) {
    if state().settings {
        return;
    }
    let detail = view::detail_at(x) && state().page != Page::Sources;
    let a = state();
    if detail {
        a.detail_scroll = (a.detail_scroll - delta).max(0.0);
    } else {
        a.scroll = (a.scroll - delta).max(0.0);
    }
    invalidate();
}

fn keyboard(hwnd: HWND, key: u16) -> bool {
    if key == VK_ESCAPE.0 {
        if state().settings {
            state().settings = false;
        } else if state().details {
            state().details = false;
        } else {
            state().search.clear();
            reset_scroll();
        }
        invalidate();
        return true;
    }
    if key == VK_F5.0 {
        rescan();
        return true;
    }
    if (key == b'F' as u16 && app2d::key_down(VK_CONTROL.0)) || key == 0x7A {
        if let Some((r, action)) = state()
            .points
            .iter()
            .find(|(_, action)| *action == Action::Search)
            .cloned()
        {
            dispatch(action, r);
        }
        return true;
    }
    if key == VK_TAB.0 {
        let reverse = app2d::key_down(VK_SHIFT.0);
        let a = state();
        let points = &a.points;
        if !points.is_empty() {
            let previous = points
                .iter()
                .position(|(_, action)| Some(action) == a.focused.as_ref());
            let next = match previous {
                Some(index) if reverse => (index + points.len() - 1) % points.len(),
                Some(index) => (index + 1) % points.len(),
                None if reverse => points.len() - 1,
                None => 0,
            };
            a.focused = Some(points[next].1.clone());
            invalidate();
        }
        return true;
    }
    if key == VK_RETURN.0 || key == VK_SPACE.0 {
        let focused = state().focused.clone();
        if let Some((bounds, action)) = state()
            .points
            .iter()
            .find(|(_, action)| Some(action) == focused.as_ref())
            .cloned()
        {
            dispatch(action, bounds);
        } else if key == VK_RETURN.0 && !state().settings {
            if let Some(game) = selected() {
                dispatch(Action::Select(game.id), RectF::default());
            }
        }
        return true;
    }
    if matches!(key, 0x21 | 0x22 | 0x26 | 0x28) {
        scroll(
            if matches!(key, 0x21 | 0x26) {
                170.0
            } else {
                -170.0
            },
            250.0,
        );
        return true;
    }
    let _ = hwnd;
    false
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if APP.get().is_none() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        match msg {
            WM_PAINT => return app2d::wm_paint(hwnd, view::paint),
            WM_ERASEBKGND => return LRESULT(1),
            WM_SIZE if app2d::wnd() == hwnd => {
                app2d::field_close();
                app2d::on_size(lp);
            }
            WM_DPICHANGED => app2d::on_dpi(wp, lp),
            WM_SETTINGCHANGE => invalidate(),
            WM_GETMINMAXINFO => {
                let scale =
                    comum::windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                let info = &mut *(lp.0 as *mut MINMAXINFO);
                info.ptMinTrackSize = POINT {
                    x: (620.0 * scale) as i32,
                    y: (410.0 * scale) as i32,
                };
                return LRESULT(0);
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
                let p = view::Palette::current();
                return app2d::field_colors(
                    HDC(wp.0 as *mut _),
                    app2d::colorref(
                        (p.field.r * 255.0) as u8,
                        (p.field.g * 255.0) as u8,
                        (p.field.b * 255.0) as u8,
                    ),
                );
            }
            WM_TIMER if wp.0 == POLL => {
                update();
                let h = app2d::s().field.h;
                if !h.is_invalid() {
                    let len = GetWindowTextLengthW(h);
                    let mut buf = vec![0; (len + 1) as usize];
                    let count = GetWindowTextW(h, &mut buf) as usize;
                    let value = from_w(&buf[..count]);
                    if state().search != value {
                        state().search = value;
                        reset_scroll();
                        invalidate();
                    }
                }
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let scale = app2d::sc();
                let (x, y) = (
                    get_x_lparam(lp) as f32 / scale,
                    get_y_lparam(lp) as f32 / scale,
                );
                let action = hit(x, y).map(|(_, action)| action);
                if state().hover != action {
                    state().hover = action;
                    invalidate();
                }
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let _ = SetFocus(hwnd);
                let scale = app2d::sc();
                if let Some((bounds, action)) = hit(
                    get_x_lparam(lp) as f32 / scale,
                    get_y_lparam(lp) as f32 / scale,
                ) {
                    state().focused = None;
                    if msg == WM_LBUTTONDBLCLK {
                        if let Action::Select(id) = &action {
                            if let Some(game) = state().games.iter().find(|g| g.id == *id).cloned()
                            {
                                launch(&game);
                                return LRESULT(0);
                            }
                        }
                    }
                    dispatch(action, bounds);
                }
            }
            WM_MOUSEWHEEL => {
                let p = app2d::screen_to_client(hwnd, lp);
                scroll(
                    app2d::wheel_delta(wp) / 120.0 * 105.0,
                    p.x as f32 / app2d::sc(),
                );
            }
            WM_KEYDOWN if keyboard(hwnd, wp.0 as u16) => return LRESULT(0),
            WM_DESTROY => {
                let _ = KillTimer(hwnd, POLL);
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

fn window_size() -> (i32, i32) {
    use comum::windows::Win32::Graphics::Gdi::*;
    use comum::windows::Win32::UI::HiDpi::GetDpiForSystem;
    unsafe {
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let mut monitor = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(
            MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY),
            &mut monitor,
        )
        .as_bool()
        {
            return (1196, 727);
        }
        let dpi = GetDpiForSystem().max(96) as i32;
        let width = (monitor.rcWork.right - monitor.rcWork.left - 20) * 96 / dpi;
        let height = (monitor.rcWork.bottom - monitor.rcWork.top - 20) * 96 / dpi;
        (1196.min(width.max(620)), 727.min(height.max(410)))
    }
}

fn main() {
    if !app2d::init() {
        return;
    }
    let (send, updates) = mpsc::channel();
    let (artwork, requests) = mpsc::channel::<Game>();
    let replies = send.clone();
    std::thread::spawn(move || {
        while let Ok(game) = requests.recv() {
            if let Some(art) = library::fetch_metadata(&game) {
                if replies.send(Update::Art(game.id, art)).is_err() {
                    break;
                }
            }
        }
    });
    let prefs = library::load_preferences();
    *APP.get() = Some(State {
        games: Vec::new(),
        page: Page::Library,
        filter: None,
        selected: None,
        search: String::new(),
        scroll: 0.0,
        detail_scroll: 0.0,
        details: false,
        settings: false,
        matches: Vec::new(),
        prefs,
        revision: 0,
        busy: false,
        updates,
        send,
        artwork,
        requested: HashSet::new(),
        points: Vec::new(),
        hover: None,
        focused: None,
        view: view::Resources::new(),
        encore: None,
        installed: HashMap::new(),
        encore_busy: false,
    });
    app2d::set_bar_wanted(42.0);
    let (width, height) = photo::requested_size().unwrap_or_else(window_size);
    let Some(hwnd) = app2d::create_main("WacOSGamesWindow", &title(), wnd_proc, width, height)
    else {
        return;
    };
    if app2d::modo_foto() {
        if !photo::configure() {
            let folders = state().prefs.manual_folders.clone();
            state().games = library::scan(&folders);
            recount();
        }
    } else {
        probe_encore();
        unsafe {
            let _ = SetTimer(hwnd, POLL, 70, None);
        }
        rescan();
    }
    app2d::show(hwnd, SW_SHOWNORMAL);
    std::process::exit(app2d::run());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "reads installed-game manifests on the current Windows machine without launching games"]
    fn read_current_machine_library() {
        let preferences = library::load_preferences();
        let games = library::scan(&preferences.manual_folders);
        let mut ids = HashSet::new();
        assert!(games
            .iter()
            .all(|game| !game.name.trim().is_empty() && ids.insert(&game.id)));
        eprintln!(
            "{} installed games found by the production scanner",
            games.len()
        );
    }
}
