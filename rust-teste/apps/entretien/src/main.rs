#![windows_subsystem = "windows"]

mod cleanup;
mod storage;
mod view;

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender},
    Arc,
};

use comum::app2d;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Dwm::*;
use comum::windows::Win32::UI::{
    Controls::WM_MOUSELEAVE, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*,
};
use comum::{get_x_lparam, get_y_lparam, in_rect, pt, Global, Ponto, RectF};

use cleanup::{Group, GroupKind, RecycleBin, RecycleOutcome, ScanReport};
use storage::{ScanProgress, ScanResult, Volume};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Cleanup,
    Storage,
    History,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Caches,
    Temporary,
    RecycleBin,
}

impl Category {
    fn title(self) -> &'static str {
        match self {
            Self::Caches => "Caches des applications",
            Self::Temporary => "Fichiers temporaires",
            Self::RecycleBin => "Corbeille",
        }
    }

    fn includes(self, group: &Group) -> bool {
        matches!(
            (self, group.kind),
            (Self::Caches, GroupKind::Browser | GroupKind::App)
                | (Self::Temporary, GroupKind::Temporary)
        )
    }
}

#[derive(Clone, PartialEq)]
enum Action {
    Close,
    Minimize,
    Zoom,
    Navigate(Page),
    Refresh,
    Examine,
    VolumeMenu,
    Volume(String),
    Category(Category),
    ToggleCategory(Category),
    Detail(String),
    ToggleGroup(String),
    BackToGroups,
    Open(PathBuf),
    RecycleBin,
    ConfirmRecycle(RecycleBin),
    EmptyRecycle,
    Confirm,
    CancelConfirmation,
    Clean,
    ScanStorage,
    CancelScan,
}

enum Event {
    Volumes(Vec<Volume>, HashMap<String, ScanResult>),
    Cleanup(ScanReport),
    Cleaned(cleanup::CleanupReport, ScanReport, Vec<Volume>),
    Progress(ScanProgress),
    Storage(String, Result<ScanResult, String>),
    Recycled(String, RecycleOutcome, ScanReport, Vec<Volume>),
}

#[derive(Clone, Copy)]
struct Scrollbar {
    track: RectF,
    thumb: RectF,
    detail: bool,
}

struct Drag {
    detail: bool,
    grab: f32,
}

struct State {
    page: Page,
    category: Category,
    detail: Option<String>,
    volumes: Vec<Volume>,
    volume: Option<String>,
    requested_drive: Option<String>,
    unavailable_drive: Option<String>,
    report: Option<ScanReport>,
    selected: HashSet<String>,
    cleaning: bool,
    refreshing: bool,
    confirmation: bool,
    recycle_confirmation: Option<RecycleBin>,
    recycle_busy: bool,
    recycle_status: Option<String>,
    cleaned: Option<cleanup::CleanupReport>,
    saved_storage: HashMap<String, ScanResult>,
    progress: Option<ScanProgress>,
    scan: Option<(String, Arc<AtomicBool>)>,
    storage_error: HashMap<String, String>,
    send: Sender<Event>,
    receive: Receiver<Event>,
    hits: Vec<(RectF, Action)>,
    pointer: Ponto,
    tracking: bool,
    focus: Option<Action>,
    scroll: f32,
    scroll_max: f32,
    detail_scroll: f32,
    detail_scroll_max: f32,
    detail_bounds: RectF,
    accent: String,
    dark: bool,
    scrollbar: Option<Scrollbar>,
    detail_scrollbar: Option<Scrollbar>,
    drag: Option<Drag>,
}

static APP: Global<Option<State>> = Global::new(None);

fn inr(rect: &RectF, point: Ponto) -> bool {
    in_rect(rect, point.x, point.y)
}

fn state() -> &'static mut State {
    APP.get().as_mut().expect("state initialized")
}

impl State {
    fn new() -> Self {
        let (send, receive) = mpsc::channel();
        let mut args = std::env::args_os().skip(1);
        let requested_drive = args
            .find(|arg| arg == "--drive")
            .and_then(|_| args.next())
            .map(|drive| {
                drive
                    .to_string_lossy()
                    .trim_end_matches(['\\', '/'])
                    .to_ascii_uppercase()
            });
        Self {
            page: if requested_drive.is_some() {
                Page::Storage
            } else {
                Page::Overview
            },
            category: Category::Caches,
            detail: None,
            volumes: Vec::new(),
            volume: None,
            requested_drive,
            unavailable_drive: None,
            report: None,
            selected: HashSet::new(),
            cleaning: false,
            refreshing: false,
            confirmation: false,
            recycle_confirmation: None,
            recycle_busy: false,
            recycle_status: None,
            cleaned: None,
            saved_storage: HashMap::new(),
            progress: None,
            scan: None,
            storage_error: HashMap::new(),
            send,
            receive,
            hits: Vec::new(),
            pointer: pt(-1.0, -1.0),
            tracking: false,
            focus: None,
            scroll: 0.0,
            scroll_max: 0.0,
            detail_scroll: 0.0,
            detail_scroll_max: 0.0,
            detail_bounds: RectF::default(),
            accent: String::new(),
            dark: false,
            scrollbar: None,
            detail_scrollbar: None,
            drag: None,
        }
    }

    fn volume(&self) -> Option<&Volume> {
        self.volumes
            .iter()
            .find(|volume| Some(&volume.id) == self.volume.as_ref())
    }

    fn storage_volume(&self) -> Option<&Volume> {
        if self.unavailable_drive.is_some() {
            return None;
        }
        self.volume()
            .or_else(|| self.volumes.iter().find(|volume| volume.connected))
    }

    fn navigate(&mut self, page: Page) {
        self.page = page;
        self.detail = None;
        self.scroll = 0.0;
        self.detail_scroll = 0.0;
        self.focus = None;
    }

    fn recycle_bins(&self) -> impl Iterator<Item = &RecycleBin> {
        let volume = self.volume();
        self.report
            .iter()
            .flat_map(|report| &report.recycle_bins)
            .filter(move |bin| {
                volume.is_none_or(|volume| {
                    volume
                        .root
                        .to_string_lossy()
                        .trim_end_matches(['\\', '/'])
                        .eq_ignore_ascii_case(&bin.drive)
                })
            })
    }

    fn groups(&self) -> impl Iterator<Item = &Group> {
        let filter = self.volume().map(|volume| {
            volume
                .root
                .to_string_lossy()
                .trim_end_matches(['\\', '/'])
                .to_ascii_uppercase()
        });
        self.report
            .iter()
            .flat_map(|report| &report.groups)
            .filter(move |group| {
                let group_drive = group.drive.trim_end_matches(['\\', '/']);
                filter
                    .as_ref()
                    .is_none_or(|drive| group_drive.eq_ignore_ascii_case(drive))
            })
    }

    fn selected_summary(&self) -> (u64, u64) {
        self.groups()
            .filter(|group| self.selected.contains(&group.id))
            .fold((0, 0), |(bytes, files), group| {
                (
                    bytes.saturating_add(group.bytes),
                    files.saturating_add(group.files),
                )
            })
    }
}

fn refresh(app: &mut State) {
    if app.refreshing || app.cleaning || app.recycle_busy {
        return;
    }
    app.refreshing = true;
    app.cleaned = None;
    app.recycle_status = None;
    let send = app.send.clone();
    std::thread::spawn(move || {
        let volumes = storage::volumes();
        let saved = volumes
            .iter()
            .filter_map(|volume| {
                storage::load_result(volume).map(|result| (volume.id.clone(), result))
            })
            .collect();
        let _ = send.send(Event::Volumes(volumes, saved));
        let _ = send.send(Event::Cleanup(cleanup::scan()));
    });
}

fn scan_storage(app: &mut State) {
    let Some(volume) = app
        .storage_volume()
        .filter(|volume| volume.connected)
        .cloned()
    else {
        return;
    };
    if app.scan.is_some() {
        return;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    app.scan = Some((volume.id.clone(), cancel.clone()));
    app.progress = None;
    app.storage_error.remove(&volume.id);
    let send = app.send.clone();
    std::thread::spawn(move || {
        let result = storage::scan(&volume, &cancel, |progress| {
            let _ = send.send(Event::Progress(progress));
        });
        let _ = send.send(Event::Storage(volume.id, result));
    });
}

fn apply_report(app: &mut State, report: ScanReport) {
    app.selected
        .retain(|id| report.groups.iter().any(|group| &group.id == id));
    app.detail = app
        .detail
        .take()
        .filter(|id| report.groups.iter().any(|group| &group.id == id));
    app.report = Some(report);
}

fn apply_volumes(app: &mut State, mut volumes: Vec<Volume>) {
    if let Some(selected) = app.volume() {
        if !volumes.iter().any(|volume| volume.id == selected.id) {
            let mut disconnected = selected.clone();
            disconnected.connected = false;
            volumes.push(disconnected);
        }
    }
    app.volumes = volumes;
}
fn drain_events(app: &mut State) -> bool {
    let mut changed = false;
    while let Ok(event) = app.receive.try_recv() {
        changed = true;
        match event {
            Event::Volumes(volumes, saved) => {
                if let Some(requested) = app.requested_drive.take() {
                    app.volume = volumes
                        .iter()
                        .find(|volume| {
                            volume.connected
                                && volume
                                    .root
                                    .to_string_lossy()
                                    .trim_end_matches(['\\', '/'])
                                    .eq_ignore_ascii_case(&requested)
                        })
                        .map(|volume| volume.id.clone());
                    if app.volume.is_none() {
                        app.unavailable_drive = Some(requested);
                    }
                }
                apply_volumes(app, volumes);
                for (id, result) in saved {
                    let is_newer = app
                        .saved_storage
                        .get(&id)
                        .is_none_or(|other| other.snapshot.scanned_at < result.snapshot.scanned_at);
                    if is_newer {
                        app.saved_storage.insert(id, result);
                    }
                }
            }
            Event::Cleanup(report) => {
                app.refreshing = false;
                apply_report(app, report);
            }
            Event::Cleaned(result, report, volumes) => {
                app.cleaning = false;
                app.cleaned = Some(result);
                app.selected.clear();
                apply_volumes(app, volumes);
                apply_report(app, report);
            }
            Event::Progress(progress) => app.progress = Some(progress),
            Event::Storage(id, result) => {
                app.scan = None;
                app.progress = None;
                match result {
                    Ok(result) if result.completed => {
                        if let Some(error) = &result.save_error {
                            app.storage_error.insert(id.clone(), error.clone());
                        }
                        app.saved_storage.insert(id, result);
                    }
                    Ok(_) => {
                        app.storage_error.insert(id, "Analyse annulée.".into());
                    }
                    Err(error) => {
                        app.storage_error.insert(id, error);
                    }
                }
            }
            Event::Recycled(drive, outcome, report, volumes) => {
                app.recycle_busy = false;
                apply_volumes(app, volumes);
                apply_report(app, report);
                app.recycle_status = Some(match outcome {
                    RecycleOutcome::Emptied => format!("Corbeille de {drive} vidée."),
                    RecycleOutcome::Changed(Some(_)) => {
                        "Le contenu de la corbeille a changé. Vérifiez le nouveau relevé.".into()
                    }
                    RecycleOutcome::Changed(None) | RecycleOutcome::Unavailable => {
                        format!("La corbeille de {drive} est indisponible.")
                    }
                    RecycleOutcome::Cancelled => "Vidage annulé.".into(),
                });
            }
        }
    }
    changed
}

fn start_clean(app: &mut State) {
    if !app.confirmation || app.refreshing || app.cleaning {
        return;
    }
    app.confirmation = false;
    let selected: HashSet<_> = app
        .groups()
        .filter(|group| app.selected.contains(&group.id) && group.files != 0)
        .map(|group| group.id.clone())
        .collect();
    if selected.is_empty() {
        return;
    }
    let Some(report) = app.report.take() else {
        return;
    };
    app.cleaning = true;
    app.cleaned = None;
    app.recycle_status = None;
    let send = app.send.clone();
    std::thread::spawn(move || {
        let cleaned = cleanup::clean(&report, &selected);
        let report = cleanup::scan();
        let _ = send.send(Event::Cleaned(cleaned, report, storage::volumes()));
    });
}

fn open_path(path: &Path) {
    let finder = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("WacOSFinder.exe"));
    if finder.is_some_and(|finder| std::process::Command::new(finder).arg(path).spawn().is_ok()) {
        return;
    }
    comum::shell_open(&path.to_string_lossy(), None);
}

fn volume_menu(
    h: HWND,
    cleanup: bool,
    volumes: Vec<Volume>,
    current: Option<String>,
    anchor: RectF,
) -> Option<String> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        if cleanup {
            app2d::append_menu(
                menu,
                if current.is_none() {
                    MF_CHECKED
                } else {
                    MF_STRING
                },
                1,
                "Tous les disques",
            );
            app2d::append_menu(menu, MF_SEPARATOR, 0, "");
        }
        for (index, volume) in volumes.iter().enumerate() {
            let flags = if Some(&volume.id) == current.as_ref() {
                MF_CHECKED
            } else {
                MF_STRING
            };
            app2d::append_menu(menu, flags, index + 2, &view::volume_name(volume));
        }
        let scale = app2d::sc();
        let pos = app2d::to_screen(
            h,
            (anchor.left * scale) as i32,
            (anchor.bottom * scale) as i32 + 3,
        );
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, pos.x, pos.y, 0, h, None).0;
        let _ = DestroyMenu(menu);
        match picked {
            0 => None,
            1 => Some(String::new()),
            choice => volumes
                .get((choice - 2) as usize)
                .map(|volume| volume.id.clone()),
        }
    }
}

fn dispatch(h: HWND, mut action: Action) {
    let app = state();
    if app.recycle_busy
        || (app.confirmation
            && !matches!(
                action,
                Action::CancelConfirmation | Action::Clean | Action::EmptyRecycle
            ))
    {
        return;
    }
    if action == Action::VolumeMenu {
        let app = state();
        let Some((anchor, _)) = app
            .hits
            .iter()
            .find(|(_, target)| *target == Action::VolumeMenu)
        else {
            return;
        };
        let cleanup = app.page == Page::Cleanup;
        let current = if cleanup {
            app.volume()
        } else {
            app.storage_volume()
        }
        .map(|volume| volume.id.clone());
        let Some(id) = volume_menu(h, cleanup, app.volumes.clone(), current, *anchor) else {
            return;
        };
        action = Action::Volume(id);
    }
    let app = state();
    match action {
        Action::Close => unsafe {
            let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
        },
        Action::Minimize => unsafe {
            let _ = ShowWindow(h, SW_MINIMIZE);
        },
        Action::Zoom => comum::ampliacao::alternar(h),
        Action::Navigate(page) => app.navigate(page),
        Action::Refresh => refresh(app),
        Action::Examine => {
            app.volume = None;
            app.navigate(Page::Cleanup);
        }
        Action::Volume(id) => {
            if app.page == Page::Overview {
                app.navigate(Page::Storage);
            }
            app.volume = (!id.is_empty()).then_some(id);
            app.detail = None;
            app.scroll = 0.0;
            app.detail_scroll = 0.0;
            app.unavailable_drive = None;
        }
        Action::Category(category) => {
            app.category = category;
            app.detail = None;
            app.detail_scroll = 0.0;
        }
        Action::ToggleCategory(category) => {
            app.cleaned = None;
            let ids: Vec<_> = app
                .groups()
                .filter(|group| category.includes(group) && group.files != 0)
                .map(|group| group.id.clone())
                .collect();
            let remove = ids.iter().all(|id| app.selected.contains(id));
            for id in ids {
                if remove {
                    app.selected.remove(&id);
                } else {
                    app.selected.insert(id);
                }
            }
        }
        Action::Detail(id) => {
            app.detail = Some(id);
            app.detail_scroll = 0.0;
        }
        Action::ToggleGroup(id) => {
            app.cleaned = None;
            if !app.selected.remove(&id) {
                app.selected.insert(id);
            }
        }
        Action::BackToGroups => {
            app.detail = None;
            app.detail_scroll = 0.0;
            app.focus = None;
        }
        Action::Open(path) => open_path(&path),
        Action::RecycleBin => {
            comum::shell_open("shell:RecycleBinFolder", None);
        }
        Action::ConfirmRecycle(expected) => {
            if !app.refreshing && !app.cleaning {
                app.recycle_confirmation = Some(expected);
                app.confirmation = true;
                app.focus = Some(Action::CancelConfirmation);
                app.hits.clear();
            }
        }
        Action::EmptyRecycle => {
            if app.confirmation {
                if let Some(expected) = app.recycle_confirmation.take() {
                    app.confirmation = false;
                    app.recycle_busy = true;
                    app.recycle_status = None;
                    app.hits.clear();
                    let send = app.send.clone();
                    let owner = h.0 as isize;
                    std::thread::spawn(move || {
                        use comum::windows::Win32::System::Com::*;
                        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                        let outcome = cleanup::empty_recycle_bin(owner, &expected);
                        if com.is_ok() {
                            unsafe {
                                CoUninitialize();
                            }
                        }
                        let _ = send.send(Event::Recycled(
                            expected.drive,
                            outcome,
                            cleanup::scan(),
                            storage::volumes(),
                        ));
                    });
                }
            }
        }
        Action::Confirm => {
            app.confirmation = app.selected_summary().1 != 0;
            app.hits.clear();
            app.focus = Some(Action::CancelConfirmation);
        }
        Action::CancelConfirmation => {
            app.confirmation = false;
            let recycle = app.recycle_confirmation.take();
            app.focus = recycle
                .map(Action::ConfirmRecycle)
                .or(Some(Action::Confirm));
            app.hits.clear();
        }
        Action::Clean => start_clean(app),
        Action::ScanStorage => scan_storage(app),
        Action::CancelScan => {
            if let Some((_, cancel)) = &app.scan {
                cancel.store(true, Ordering::Relaxed);
            }
        }
        Action::VolumeMenu => unreachable!(),
    }
    app2d::invalidate();
}

unsafe fn hit_frame(h: HWND, l: LPARAM) -> LRESULT {
    let point = app2d::screen_to_client(h, l);
    let scale = app2d::sc();
    let mut bounds = RECT::default();
    let _ = GetClientRect(h, &mut bounds);
    let (x, y) = (point.x, point.y);
    if !IsZoomed(h).as_bool() {
        let edge = (6.0 * scale).round() as i32;
        let hit = match (
            x < edge,
            x >= bounds.right - edge,
            y < edge,
            y >= bounds.bottom - edge,
        ) {
            (true, _, true, _) => HTTOPLEFT,
            (_, true, true, _) => HTTOPRIGHT,
            (true, _, _, true) => HTBOTTOMLEFT,
            (_, true, _, true) => HTBOTTOMRIGHT,
            (true, _, _, _) => HTLEFT,
            (_, true, _, _) => HTRIGHT,
            (_, _, true, _) => HTTOP,
            (_, _, _, true) => HTBOTTOM,
            _ => HTCLIENT,
        };
        if hit != HTCLIENT {
            return LRESULT(hit as isize);
        }
    }
    let point = pt(x as f32 / scale, y as f32 / scale);
    if point.y < 48.0
        && !state().confirmation
        && !state().hits.iter().any(|(rect, _)| inr(rect, point))
    {
        return LRESULT(HTCAPTION as isize);
    }
    LRESULT(HTCLIENT as isize)
}

fn drag_scroll(app: &mut State, y: f32) {
    let Some(drag) = &app.drag else { return };
    let bar = if drag.detail {
        app.detail_scrollbar
    } else {
        app.scrollbar
    };
    let Some(bar) = bar else { return };
    let (offset, max) = if drag.detail {
        (&mut app.detail_scroll, app.detail_scroll_max)
    } else {
        (&mut app.scroll, app.scroll_max)
    };
    let travel = bar.track.bottom - bar.track.top - (bar.thumb.bottom - bar.thumb.top);
    if travel > 0.0 {
        *offset = ((y - drag.grab - bar.track.top) / travel).clamp(0.0, 1.0) * max;
    }
}
extern "system" fn wnd_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if app2d::wnd().0.is_null() {
            if msg == WM_NCCALCSIZE && w.0 != 0 {
                return LRESULT(0);
            }
            return DefWindowProcW(h, msg, w, l);
        }
        let scale = app2d::sc();
        let client_point = || {
            pt(
                get_x_lparam(l) as f32 / scale,
                get_y_lparam(l) as f32 / scale,
            )
        };
        match msg {
            WM_NCCALCSIZE if w.0 != 0 => {
                if IsZoomed(h).as_bool() {
                    let bounds = &mut (*(l.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
                    let dpi = GetDpiForWindow(h);
                    let x = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    let y = GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    bounds.left += x;
                    bounds.top += y;
                    bounds.right -= x;
                    bounds.bottom -= y;
                }
                return LRESULT(0);
            }
            WM_NCHITTEST => return hit_frame(h, l),
            WM_NCLBUTTONDBLCLK if w.0 == HTCAPTION as usize => comum::ampliacao::alternar(h),
            WM_GETMINMAXINFO => {
                (*(l.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT {
                    x: (760.0 * scale) as i32,
                    y: (545.0 * scale) as i32,
                };
            }
            WM_SIZE => {
                if w.0 != SIZE_MINIMIZED as usize {
                    app2d::on_size(l);
                    app2d::invalidate();
                }
            }
            WM_DPICHANGED => app2d::on_dpi(w, l),
            WM_PAINT => return app2d::wm_paint(h, view::paint),
            WM_ERASEBKGND => return LRESULT(1),
            WM_TIMER if w.0 == 1 => {
                if drain_events(state()) {
                    app2d::invalidate();
                }
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SETFOCUS => {
                update_theme(h);
                app2d::invalidate();
            }
            WM_MOUSEMOVE => {
                let app = state();
                let next = client_point();
                if app.drag.is_some() {
                    drag_scroll(app, next.y);
                    app2d::invalidate();
                }
                let old_hover = app
                    .hits
                    .iter()
                    .rev()
                    .find(|(rect, _)| inr(rect, app.pointer))
                    .map(|(_, action)| action);
                let new_hover = app
                    .hits
                    .iter()
                    .rev()
                    .find(|(rect, _)| inr(rect, next))
                    .map(|(_, action)| action);
                let bar_hover = |point| {
                    [app.detail_scrollbar, app.scrollbar]
                        .into_iter()
                        .flatten()
                        .any(|bar| inr(&bar.track, point))
                };
                if old_hover != new_hover || bar_hover(next) != bar_hover(app.pointer) {
                    app2d::invalidate();
                }
                app.pointer = next;
                if !app.tracking {
                    let mut tracking = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: h,
                        dwHoverTime: 0,
                    };
                    app.tracking = TrackMouseEvent(&mut tracking).is_ok();
                }
            }
            WM_MOUSELEAVE => {
                state().tracking = false;
                state().pointer = pt(-1.0, -1.0);
                app2d::invalidate();
            }
            WM_LBUTTONDOWN if !state().confirmation && !state().recycle_busy => {
                let app = state();
                let point = client_point();
                let selected = [app.detail_scrollbar, app.scrollbar]
                    .into_iter()
                    .flatten()
                    .find(|bar| inr(&bar.track, point));
                if let Some(bar) = selected {
                    let grab = if inr(&bar.thumb, point) {
                        point.y - bar.thumb.top
                    } else {
                        (bar.thumb.bottom - bar.thumb.top) / 2.0
                    };
                    app.drag = Some(Drag {
                        detail: bar.detail,
                        grab,
                    });
                    SetCapture(h);
                    drag_scroll(app, point.y);
                    app2d::invalidate();
                }
            }
            WM_CAPTURECHANGED => state().drag = None,
            WM_LBUTTONUP if state().drag.take().is_some() => {
                let _ = ReleaseCapture();
                app2d::invalidate();
            }
            WM_LBUTTONUP => {
                let point = client_point();
                let app = state();
                app.focus = None;
                if let Some((_, action)) = app
                    .hits
                    .iter()
                    .rev()
                    .find(|(rect, _)| inr(rect, point))
                    .cloned()
                {
                    dispatch(h, action);
                }
            }
            WM_MOUSEWHEEL if !state().confirmation => {
                let point = app2d::screen_to_client(h, l);
                let app = state();
                let delta = app2d::wheel_delta(w) / 120.0 * 54.0;
                if app.page == Page::Cleanup
                    && inr(
                        &app.detail_bounds,
                        pt(point.x as f32 / scale, point.y as f32 / scale),
                    )
                {
                    app.detail_scroll =
                        (app.detail_scroll - delta).clamp(0.0, app.detail_scroll_max);
                } else {
                    app.scroll = (app.scroll - delta).clamp(0.0, app.scroll_max);
                }
                app2d::invalidate();
            }
            WM_KEYDOWN => {
                match VIRTUAL_KEY(w.0 as u16) {
                    VK_ESCAPE if state().confirmation => dispatch(h, Action::CancelConfirmation),
                    VK_ESCAPE if state().detail.is_some() => dispatch(h, Action::BackToGroups),
                    VK_TAB => {
                        let app = state();
                        let len = app.hits.len();
                        if len > 0 {
                            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                            let current = app
                                .hits
                                .iter()
                                .position(|(_, action)| Some(action) == app.focus.as_ref());
                            let next = match (current, shift) {
                                (None, false) => 0,
                                (None, true) => len - 1,
                                (Some(n), false) => (n + 1) % len,
                                (Some(n), true) => (n + len - 1) % len,
                            };
                            app.focus = Some(app.hits[next].1.clone());
                            app2d::invalidate();
                        }
                    }
                    VK_RETURN | VK_SPACE if l.0 & (1 << 30) == 0 => {
                        if let Some(action) = state().focus.clone().filter(|action| {
                            state().hits.iter().any(|(_, target)| target == action)
                        }) {
                            dispatch(h, action);
                        }
                    }
                    VK_HOME | VK_END | VK_NEXT | VK_PRIOR => {
                        let app = state();
                        if !app.confirmation {
                            app.scroll = match VIRTUAL_KEY(w.0 as u16) {
                                VK_HOME => 0.0,
                                VK_END => app.scroll_max,
                                VK_NEXT => (app.scroll + 220.0).min(app.scroll_max),
                                _ => (app.scroll - 220.0).max(0.0),
                            };
                            app2d::invalidate();
                        }
                    }
                    _ => return DefWindowProcW(h, msg, w, l),
                }
            }
            WM_CLOSE if state().confirmation => dispatch(h, Action::CancelConfirmation),
            WM_CLOSE if state().cleaning || state().recycle_busy => return LRESULT(0),
            WM_DESTROY => {
                if let Some((_, cancel)) = &state().scan {
                    cancel.store(true, Ordering::Relaxed);
                }
                let _ = KillTimer(h, 1);
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(h, msg, w, l),
        }
    }
    LRESULT(0)
}

fn update_theme(h: HWND) {
    let settings = comum::ajustes::ler_padrao();
    let app = state();
    app.accent = settings.get("destaque").cloned().unwrap_or_default();
    app.dark = match settings.get("tema").map(String::as_str) {
        Some("claro") => false,
        Some("escuro") => true,
        _ => app2d::dark(),
    };
    let dark = BOOL::from(app.dark);
    unsafe {
        let _ = DwmSetWindowAttribute(
            h,
            DWMWINDOWATTRIBUTE(20),
            (&dark as *const BOOL).cast::<c_void>(),
            4,
        );
    }
}

fn main() {
    if !app2d::init() {
        return;
    }
    *APP.get() = Some(State::new());
    let Some(h) = app2d::create_main("WacOSMaintenanceWindow", "Entretien", wnd_proc, 1090, 710)
    else {
        return;
    };
    unsafe {
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            4,
        );
        let _ = SetWindowPos(
            h,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        SetTimer(h, 1, 100, None);
    }
    update_theme(h);
    app2d::show(h, SW_SHOW);
    refresh(state());
    app2d::run();
}
