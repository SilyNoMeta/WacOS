#![windows_subsystem = "windows"]

mod library;
mod photo;
mod view;

use comum::acoes_app;
use comum::app2d::{self, invalidate};
use comum::ctxmenu::{self, Item};
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Gdi::HDC;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::*;
use library::{Game, Metadata, Preferences, Store};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};

const POLL: usize = 1;
const FIELD_BLURRED: u32 = WM_APP + 77;
const SEARCH_FONT_SIZE: f32 = 14.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Library,
    Favorites,
    Sources,
}

#[derive(Clone, PartialEq, Eq)]
enum Action {
    Page(Page),
    Settings,
    Search,
    SourceFilter,
    AddFolder,
    AddFirstFolder,
    RemoveFolder(usize),
    Refresh,
    Select(String),
    GameMenu(String),
    Favorite,
    Play,
    Resume(String),
    RecentPrevious,
    RecentNext,
    Folder,
    Back,
}

enum Update {
    Scan(u64, Vec<Game>),
    Art(String, Metadata),
}

struct State {
    games: Vec<Game>,
    page: Page,
    filter: Option<Store>,
    selected: Option<String>,
    search: String,
    scroll: f32,
    recent_offset: usize,
    detail_scroll: f32,
    details: bool,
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

fn recent_games() -> Vec<Game> {
    let a = state();
    a.prefs
        .recently_played
        .iter()
        .filter_map(|id| a.games.iter().find(|game| &game.id == id).cloned())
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
            _ => {}
        }
    }
    if dirty {
        invalidate();
    }
}

fn reset_scroll() {
    let a = state();
    a.scroll = 0.0;
    a.detail_scroll = 0.0;
    recount();
}

fn persist() {
    if app2d::modo_foto() {
        return;
    }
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
    match library::launch(game) {
        Ok(()) => {
            let a = state();
            a.prefs.record_launch(&game.id);
            a.recent_offset = 0;
            persist();
            invalidate();
        }
        Err(error) => {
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
}

fn game_menu(id: &str, bounds: RectF) {
    let Some(game) = state().games.iter().find(|g| g.id == id).cloned() else {
        return;
    };
    let launch_uri = match &game.launch {
        library::Launch::Uri(uri) => Some(uri.as_str()),
        _ => None,
    };
    let resolved =
        acoes_app::resolver_jogo(launch_uri, game.executable.as_deref(), &game.install_dir);
    let favorite = state().prefs.favorites.contains(id);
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
    let mut items = vec![
        Item::new(t("Abrir", "Open", "Ouvrir"), 1)
            .icon(0xE768)
            .disabled(matches!(game.launch, library::Launch::Unavailable)),
        Item::new(label, 2).checked(favorite),
        Item::new(
            t("Mostrar detalhes", "Show details", "Afficher la fiche"),
            4,
        ),
    ];
    if resolved.cible.is_some() || resolved.raccourci.is_some() || game.steam_appid.is_some() {
        items.push(Item::sep());
    }
    if resolved.cible.is_some() {
        items.push(
            Item::new(
                t(
                    "Mostrar pasta do jogo no Finder",
                    "Show Game Folder in Finder",
                    "Afficher le dossier du jeu dans le Finder",
                ),
                3,
            )
            .icon(0xE838),
        );
    }
    if resolved.raccourci.is_some() {
        items.push(
            Item::new(
                t(
                    "Mostrar atalho no Finder",
                    "Show Shortcut in Finder",
                    "Afficher le raccourci dans le Finder",
                ),
                5,
            )
            .icon(0xE8A7),
        );
    }
    if game.steam_appid.is_some() {
        items.push(
            Item::new(
                t("Página na loja", "Store Page", "Page dans la boutique"),
                7,
            )
            .icon(0xE774),
        );
    }
    if resolved.desinstalacao.is_some() {
        items.push(Item::sep());
        items.push(Item::new(t("Desinstalar…", "Uninstall…", "Désinstaller…"), 6).icon(0xE74D));
    }
    let sc = app2d::sc();
    let point = app2d::to_screen(
        app2d::wnd(),
        (bounds.left * sc).round() as i32,
        (bounds.bottom * sc).round() as i32,
    );
    let command = ctxmenu::show_items(app2d::wnd(), point, &items);
    match command {
        1 => launch(&game),
        2 => self::favorite(id),
        3 | 5 => {
            if let Some(path) = if command == 3 {
                resolved.cible
            } else {
                resolved.raccourci
            } {
                if !acoes_app::abrir_local(&path) {
                    let message = t(
                        "Não foi possível abrir o local.",
                        "Couldn’t open this location.",
                        "Impossible d’ouvrir cet emplacement.",
                    );
                    app2d::message_box(
                        &format!("{message}\n\n{}", path.display()),
                        &title(),
                        MB_OK | MB_ICONERROR,
                    );
                }
            }
        }
        4 => dispatch(Action::Select(id.to_owned()), bounds),
        6 => {
            if let Some(plan) = resolved.desinstalacao {
                let question = t("Desinstalar", "Uninstall", "Désinstaller");
                let message = format!("{question} « {} » ?", game.name);
                if app2d::message_box(
                    &message,
                    &question,
                    MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                ) == IDYES
                {
                    if let Err(error) = plan.executar(app2d::wnd()) {
                        let message = t(
                            "Não foi possível desinstalar o jogo.",
                            "Couldn’t uninstall the game.",
                            "Impossible de désinstaller le jeu.",
                        );
                        app2d::message_box(
                            &format!("{message}\n\n{error}"),
                            &title(),
                            MB_OK | MB_ICONERROR,
                        );
                    }
                }
            }
        }
        7 => {
            if let Some(steam_id) = game.steam_appid {
                library::open_store_page(steam_id);
            }
        }
        _ => {}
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

fn search_input_bounds() -> RectF {
    let search = view::search_bounds(app2d::size().width);
    rf(
        search.left + 30.0,
        search.top + 2.0,
        search.right - 8.0,
        search.bottom - 2.0,
    )
}

fn set_search(value: String) {
    if state().search != value {
        state().search = value;
        reset_scroll();
        invalidate();
    }
}

fn open_search() {
    let search = state().search.clone();
    app2d::field_open(
        search_input_bounds(),
        &search,
        SEARCH_FONT_SIZE,
        false,
        |text, key| {
            set_search(if key == i32::from(VK_ESCAPE.0) {
                String::new()
            } else {
                text
            });
        },
    );
}

fn reposition_search() {
    let field = app2d::s().field.h;
    if field.is_invalid() {
        return;
    }
    let r = search_input_bounds();
    let scale = app2d::sc();
    let height = (SEARCH_FONT_SIZE * scale * 1.45).round() as i32;
    unsafe {
        let _ = SetWindowPos(
            field,
            None,
            (r.left * scale).round() as i32,
            ((r.top + r.bottom) / 2.0 * scale).round() as i32 - height / 2,
            ((r.right - r.left) * scale).round() as i32,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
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
        Action::Settings => {
            let rows = [
                (
                    1,
                    t("Gerenciar fontes…", "Manage Sources…", "Gérer les sources…"),
                    false,
                ),
                (
                    2,
                    t("Adicionar pasta…", "Add Folder…", "Ajouter un dossier…"),
                    false,
                ),
                (
                    3,
                    t(
                        "Buscar jogos instalados",
                        "Scan for Installed Games",
                        "Rechercher les jeux installés",
                    ),
                    false,
                ),
            ];
            let command = match popup(bounds, &rows) {
                1 => Action::Page(Page::Sources),
                2 => Action::AddFolder,
                3 => Action::Refresh,
                _ => return,
            };
            dispatch(command, bounds);
        }
        Action::Search => {
            let field = app2d::s().field.h;
            if !field.is_invalid() {
                unsafe {
                    let _ = SetFocus(field);
                }
                return;
            }
            let a = state();
            if matches!(a.page, Page::Home | Page::Sources) {
                a.page = Page::Library;
            }
            a.details = false;
            reset_scroll();
            open_search();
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
                if matches!(action, Action::AddFirstFolder) {
                    let a = state();
                    a.page = Page::Library;
                    a.filter = None;
                    a.search.clear();
                    reset_scroll();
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
        Action::Select(id) => {
            let a = state();
            a.selected = Some(id);
            a.details = true;
            a.detail_scroll = 0.0;
        }
        Action::GameMenu(id) => game_menu(&id, bounds),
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
        Action::Resume(id) => {
            if let Some(game) = state().games.iter().find(|g| g.id == id).cloned() {
                launch(&game);
            }
        }
        Action::RecentPrevious => {
            let a = state();
            a.recent_offset = a.recent_offset.saturating_sub(1);
        }
        Action::RecentNext => {
            let a = state();
            a.recent_offset = a.recent_offset.saturating_add(1);
        }
        Action::Folder => {
            if let Some(game) = selected() {
                show_folder(&game);
            }
        }
        Action::Back => state().details = false,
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
        if state().details {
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
    if key == VK_APPS.0 || (key == VK_F10.0 && app2d::key_down(VK_SHIFT.0)) {
        let focused = state().focused.clone();
        let card = state()
            .points
            .iter()
            .find(|(_, action)| Some(action) == focused.as_ref())
            .cloned();
        if let Some((bounds, Action::Select(id) | Action::GameMenu(id) | Action::Resume(id))) = card
        {
            game_menu(&id, bounds);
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
        } else if key == VK_RETURN.0 && matches!(state().page, Page::Library | Page::Favorites) {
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
                app2d::on_size(lp);
                reposition_search();
            }
            WM_DPICHANGED => {
                app2d::on_dpi(wp, lp);
                if !app2d::s().field.h.is_invalid() {
                    app2d::field_close();
                    open_search();
                }
            }
            FIELD_BLURRED => {
                if GetFocus() != app2d::s().field.h {
                    app2d::field_close();
                }
                return LRESULT(0);
            }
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
                return LRESULT(0);
            }
            WM_COMMAND if lp.0 != 0 && hiword(wp.0) == EN_CHANGE => {
                let h = app2d::s().field.h;
                if HWND(lp.0 as *mut _) == h {
                    let len = GetWindowTextLengthW(h);
                    let mut buf = vec![0; (len + 1) as usize];
                    let count = GetWindowTextW(h, &mut buf) as usize;
                    set_search(from_w(&buf[..count]));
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
            WM_RBUTTONUP => {
                let sc = app2d::sc();
                let x = get_x_lparam(lp) as f32 / sc;
                let y = get_y_lparam(lp) as f32 / sc;
                if let Some((_, Action::Select(id) | Action::GameMenu(id) | Action::Resume(id))) =
                    hit(x, y)
                {
                    game_menu(&id, rf(x, y, x, y));
                    invalidate();
                }
                return LRESULT(0);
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
        recent_offset: 0,
        detail_scroll: 0.0,
        details: false,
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
    });
    app2d::set_bar_wanted(48.0);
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
