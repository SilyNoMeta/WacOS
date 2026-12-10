use super::*;
use comum::windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
use comum::windows::Win32::System::SystemInformation::GetLocalTime;
use comum::windows::Win32::System::Time::FileTimeToSystemTime;
use comum::windows::Win32::UI::Controls::{
    SetScrollInfo, SetWindowTheme, ShowScrollBar, WM_MOUSELEAVE,
};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::SystemTime;

const WINDOW: PCWSTR = w!("WacOSCaptureHistory");
const TIMER: usize = 1;
const PAD: f32 = 18.0;
const HEADER: f32 = 88.0;
const GAP: f32 = 16.0;
const GRID_ROW: f32 = 200.0;
const LIST_ROW: f32 = 72.0;
const STRIP_HEADER: f32 = 48.0;
const STRIP_FOOTER: f32 = 66.0;
const QUICK_TOP: f32 = 9.0;
const QUICK_RADIUS: f32 = 16.0;

fn contains(rect: RectF, x: f32, y: f32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuickAction {
    Open,
    Copy,
    Edit,
    Recycle,
}

impl QuickAction {
    const ALL: [Self; 4] = [Self::Open, Self::Copy, Self::Edit, Self::Recycle];

    fn glyph(self) -> &'static str {
        match self {
            Self::Open => "\u{E8A7}",
            Self::Copy => "\u{E8C8}",
            Self::Edit => "\u{E70F}",
            Self::Recycle => "\u{E74D}",
        }
    }

    fn label(self) -> String {
        match self {
            Self::Open => tr("Abrir"),
            Self::Copy => tr("Copiar"),
            Self::Edit => localized("Editar", "Edit", "Modifier"),
            Self::Recycle => localized(
                "Mover para a Lixeira",
                "Move to Recycle Bin",
                "Mettre à la Corbeille",
            ),
        }
    }

    fn enabled(self, entry: &Capture) -> bool {
        self != Self::Edit || !gif(&entry.path)
    }
}

fn quick_action_buttons(frame: RectF, width: f32, bottom: f32) -> [(QuickAction, RectF); 4] {
    const SIZE: f32 = 25.0;
    const PITCH: f32 = 29.0;
    let columns = if frame.right - frame.left >= 4.0 * PITCH {
        4
    } else {
        2
    };
    let span = (columns - 1) as f32 * PITCH + SIZE;
    let rows = 4 / columns;
    let left = ((frame.left + frame.right - span) / 2.0).clamp(PAD, (width - PAD - span).max(PAD));
    let top = (frame.bottom.min(bottom) - 6.0 - (rows - 1) as f32 * PITCH - SIZE).max(QUICK_TOP);
    std::array::from_fn(|i| {
        let x = left + (i % columns) as f32 * PITCH;
        let y = top + (i / columns) as f32 * PITCH;
        (QuickAction::ALL[i], rf(x, y, x + SIZE, y + SIZE))
    })
}

fn fitted_thumbnail(frame: RectF, entry: &Capture) -> RectF {
    let ThumbState::Ready((width, height, _), _) = &entry.thumb else {
        return frame;
    };
    let fit = ((frame.right - frame.left) / *width as f32)
        .min((frame.bottom - frame.top) / *height as f32);
    let (hw, hh) = (*width as f32 * fit / 2.0, *height as f32 * fit / 2.0);
    let (x, y) = (
        (frame.left + frame.right) / 2.0,
        (frame.top + frame.bottom) / 2.0,
    );
    rf(x - hw, y - hh, x + hw, y + hh)
}

fn strip_cells(
    width: f32,
    height: f32,
    top: f32,
    count: usize,
    position: f32,
) -> impl Iterator<Item = (usize, RectF)> {
    let large_h = (height - top - STRIP_FOOTER - 16.0).clamp(72.0, 204.0);
    let large_w = (large_h * 1.65).min((width - 2.0 * PAD).max(1.0));
    let small_h = large_h * 0.62;
    let small_w = large_w * 0.55;
    let pitch = small_w + GAP;
    let available = (width - 2.0 * PAD).max(1.0);
    let total = large_w + count.saturating_sub(1) as f32 * pitch;
    let position = position.clamp(0.0, count.saturating_sub(1) as f32);
    let focus = (count.saturating_sub(1) as f32 - position) * pitch + large_w / 2.0;
    let shift = if total <= available {
        (available - total) / 2.0
    } else {
        (available / 2.0 - focus).clamp(available - total, 0.0)
    };
    let center = PAD + shift + focus;
    let limit = (width / pitch).ceil().max(0.0) as usize + 1;
    let mid_y = (top + height - STRIP_FOOTER) / 2.0;
    let selected = position.round() as usize;
    (selected.saturating_sub(limit)..(selected + limit + 1).min(count)).filter_map(move |index| {
        let delta = position - index as f32;
        let proximity = (1.0 - delta.abs()).max(0.0);
        let spread = large_w - small_w;
        let x = center + delta * pitch + delta.clamp(-1.0, 1.0) * spread / 2.0;
        let w = small_w + proximity * spread;
        let h = small_h + proximity * (large_h - small_h);
        let area = rf(x - w / 2.0, mid_y - h / 2.0, x + w / 2.0, mid_y + h / 2.0);
        (area.right > PAD && area.left < width - PAD).then_some((index, area))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Strip,
    Grid,
    List,
}

impl View {
    const ALL: [Self; 3] = [Self::Strip, Self::Grid, Self::List];
}

struct Capture {
    path: PathBuf,
    video: bool,
    modified: SystemTime,
    timestamp: String,
    local_day: (u16, u16, u16),
    application: Option<String>,
    duration: Option<String>,
    thumb: ThumbState,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Period {
    #[default]
    All,
    Today,
    Week,
    Month,
}

impl Period {
    const ALL: [Self; 4] = [Self::All, Self::Today, Self::Week, Self::Month];

    fn label(self) -> String {
        match self {
            Self::All => localized("Qualquer data", "Any date", "Toutes les dates"),
            Self::Today => localized("Hoje", "Today", "Aujourd’hui"),
            Self::Week => localized("Últimos 7 dias", "Last 7 days", "7 derniers jours"),
            Self::Month => localized("Últimos 30 dias", "Last 30 days", "30 derniers jours"),
        }
    }

    fn includes(self, entry: &Capture, now: SystemTime, today: (u16, u16, u16)) -> bool {
        match self {
            Self::All => true,
            Self::Today => entry.local_day == today,
            Self::Week | Self::Month => {
                let days = if self == Self::Week { 7 } else { 30 };
                now.duration_since(entry.modified)
                    .is_ok_and(|age| age <= Duration::from_secs(days * 86400))
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq, Default)]
enum Application {
    #[default]
    All,
    Unknown,
    Named(String),
}

impl Application {
    fn label(&self) -> String {
        match self {
            Self::All => localized(
                "Todos os aplicativos",
                "All applications",
                "Toutes les applications",
            ),
            Self::Unknown => localized(
                "Aplicativo desconhecido",
                "Unknown application",
                "Application inconnue",
            ),
            Self::Named(name) => name.clone(),
        }
    }

    fn includes(&self, entry: &Capture) -> bool {
        match self {
            Self::All => true,
            Self::Unknown => entry.application.is_none(),
            Self::Named(name) => entry.application.as_ref() == Some(name),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Images,
    Videos,
    Gifs,
    Removed,
}

impl Filter {
    const ALL: [Self; 5] = [
        Self::All,
        Self::Images,
        Self::Videos,
        Self::Gifs,
        Self::Removed,
    ];

    fn label(self) -> String {
        match self {
            Self::All => localized("Todas as capturas", "All Captures", "Toutes les captures"),
            Self::Images => localized("Imagens", "Images", "Images"),
            Self::Videos => localized("Vídeos MP4", "MP4 Videos", "Vidéos MP4"),
            Self::Gifs => localized("GIFs animados", "Animated GIFs", "GIF animés"),
            Self::Removed => localized(
                "Capturas removidas",
                "Removed Captures",
                "Captures retirées",
            ),
        }
    }

    fn includes(self, entry: &Capture, removed: bool) -> bool {
        match self {
            Self::Removed => removed,
            Self::All => !removed,
            Self::Images => !removed && !entry.video && !gif(&entry.path),
            Self::Videos => !removed && entry.video,
            Self::Gifs => !removed && gif(&entry.path),
        }
    }
}

enum ThumbState {
    New,
    Pending,
    Ready(Pixels, Option<ID2D1Bitmap>),
    Failed,
}

type Pixels = (u32, u32, Vec<u8>);
type Thumbnails = (usize, Option<Pixels>, Option<String>);

struct History {
    hwnd: HWND,
    entries: Vec<Capture>,
    list: Option<Receiver<Vec<Capture>>>,
    jobs: SyncSender<(usize, PathBuf, bool)>,
    images: Receiver<Thumbnails>,
    target: Option<ID2D1HwndRenderTarget>,
    scroll: i32,
    wheel: i32,
    selected: Option<usize>,
    clicked: Option<usize>,
    cached: std::ops::Range<usize>,
    refresh_requested: bool,
    dark: bool,
    filter: Filter,
    period: Period,
    application: Application,
    applications: Vec<Application>,
    mode: View,
    copied: Option<(PathBuf, Instant)>,
    quick: Option<Quick>,
    #[cfg(test)]
    fixture_scale: Option<f32>,
}

#[derive(Default)]
struct Quick {
    position: f32,
    drag: Option<(f32, f32)>,
    moved: bool,
    menu: bool,
    hover: Option<usize>,
    hot_action: Option<QuickAction>,
    glass: Option<QuickGlass>,
}

struct QuickGlass {
    gfx: tahoe::Gfx,
    backdrop: bool,
    size: D2D_SIZE_U,
    shadow: tahoe::Shadow,
}

impl QuickGlass {
    unsafe fn create(hwnd: HWND, width: i32, height: i32) -> Option<Self> {
        let gfx = tahoe::Gfx::init(hwnd)?;
        let backdrop = if ajustes::setting("reduzir_transparencia", "0") == "1" {
            false
        } else {
            tahoe::frame(hwnd, true);
            tahoe::fit_popup_backdrop(hwnd, QUICK_RADIUS)
        };
        let mut shadow = tahoe::Shadow::create(hwnd);
        shadow.set_radius(QUICK_RADIUS);
        Some(Self {
            gfx,
            backdrop,
            shadow,
            size: D2D_SIZE_U {
                width: width as u32,
                height: height as u32,
            },
        })
    }

    fn resize(&mut self, hwnd: HWND, size: D2D_SIZE_U) {
        if self.size == size {
            return;
        }
        self.size = size;
        self.gfx.resize(size.width, size.height);
        if self.backdrop {
            tahoe::fit_popup_backdrop(hwnd, QUICK_RADIUS);
        }
        self.shadow.update();
    }
}

thread_local! {
    static HISTORY: RefCell<Option<History>> = const { RefCell::new(None) };
}

fn index_path() -> Option<PathBuf> {
    ajustes::caminho_padrao().map(|settings| settings.with_file_name("captura-historico.txt"))
}

fn applications_path() -> Option<PathBuf> {
    index_path().map(|path| path.with_file_name("capturas-aplicativos.txt"))
}

pub(super) fn remember_screenshot(path: &Path, application: Option<&str>) {
    remember(path);
    if let (Some(index), Some(path)) = (applications_path(), path.to_str()) {
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(index) {
            let _ =
                file.write_all(format!("{path}\t{}\n", application.unwrap_or_default()).as_bytes());
        }
    }
}

fn application_index(contents: &str) -> BTreeMap<String, &str> {
    contents
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(path, name)| (path.to_lowercase(), name))
        .collect()
}

fn removed_path() -> Option<PathBuf> {
    index_path().map(|path| path.with_file_name("captura-historico-removidos.txt"))
}

fn removed_entries() -> BTreeMap<String, bool> {
    removed_path()
        .and_then(|path| fs::read_to_string(path).ok())
        .map(|records| {
            records
                .lines()
                .filter_map(|line| {
                    let (flag, filename) = line.split_once('\t')?;
                    Some((filename.to_lowercase(), flag == "1"))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn set_removed(path: &Path, removed: bool) -> std::io::Result<()> {
    let target =
        removed_path().ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    let filename = path
        .to_str()
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    fs::create_dir_all(target.parent().unwrap())?;
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(target)?
        .write_all(format!("{}\t{}\n", u8::from(removed), filename).as_bytes())
}

fn gif(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
}

pub(super) fn remember(path: &Path) {
    // Win32 capture names cannot contain line breaks. One write keeps each record together.
    if let (Some(index), Some(path)) = (index_path(), path.to_str()) {
        let _ = fs::create_dir_all(index.parent().unwrap());
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(index) {
            let _ = file.write_all(format!("{path}\n").as_bytes());
        }
    }
    HISTORY.with(|state| {
        if let Some(view) = state.borrow_mut().as_mut() {
            view.refresh_requested = true;
        }
    });
}

fn matches_mask(text: &str, mask: &[u8]) -> bool {
    text.len() == mask.len()
        && text.bytes().zip(mask).all(|(c, &m)| {
            if m == b'0' {
                c.is_ascii_digit()
            } else {
                c == m
            }
        })
}

fn number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit())
}

fn collision_suffix(suffix: &str) -> Option<&str> {
    let Some(rest) = suffix.strip_prefix(" (") else {
        return Some(suffix);
    };
    let (n, remaining) = rest.split_once(')')?;
    number(n).then_some(remaining)
}

fn capture_extension(path: &Path, video: bool) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            if video {
                extension.eq_ignore_ascii_case("mp4")
            } else {
                ["png", "jpg", "jpeg"]
                    .iter()
                    .any(|expected| extension.eq_ignore_ascii_case(expected))
            }
        })
}

fn capture_name(path: &Path, video: bool) -> bool {
    if !capture_extension(path, video) {
        return false;
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let Some((date, separator)) = (if video {
        stem.strip_prefix("Recording ").map(|rest| (rest, " "))
    } else {
        const SCREENSHOT_NAMES: &[(&str, &str)] = &[
            ("Screenshot ", " at "),
            ("Screenshot ", " "),
            ("Captura de Tela ", " às "),
            ("Capture d’écran ", " à "),
            ("スクリーンショット ", " "),
            ("Istantanea ", " alle "),
            ("截屏 ", " "),
            ("Ảnh màn hình ", " lúc "),
            ("Captura de pantalla ", " a las "),
            ("Ekran Resmi ", " "),
            ("Снимок экрана ", " в "),
            ("Bildschirmfoto ", " um "),
            ("Zrzut ekranu ", " o "),
            ("스크린샷 ", " "),
        ];
        SCREENSHOT_NAMES.iter().find_map(|(prefix, separator)| {
            let rest = stem.strip_prefix(prefix)?;
            rest.get(10..)?
                .starts_with(separator)
                .then_some((rest, *separator))
        })
    }) else {
        return false;
    };
    let Some((date, time)) = date.get(..10).zip(date.get(10 + separator.len()..)) else {
        return false;
    };
    let Some((time, suffix)) = time.get(..8).zip(time.get(8..)) else {
        return false;
    };
    matches_mask(date, b"0000-00-00")
        && matches_mask(time, b"00.00.00")
        && collision_suffix(suffix).is_some_and(|suffix| {
            suffix.is_empty() || (!video && suffix.strip_prefix(' ').is_some_and(number))
        })
}

fn local_time(ticks: u64) -> SYSTEMTIME {
    let utc = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut time = SYSTEMTIME::default();
    let mut local = FILETIME::default();
    unsafe {
        if FileTimeToLocalFileTime(&utc, &mut local).is_err()
            || FileTimeToSystemTime(&local, &mut time).is_err()
        {
            return SYSTEMTIME::default();
        }
    }
    time
}

fn local_day(time: SYSTEMTIME) -> (u16, u16, u16) {
    (time.wYear, time.wMonth, time.wDay)
}

fn local_timestamp(time: SYSTEMTIME) -> String {
    if time.wYear == 0 {
        return String::new();
    }
    if local_day(time) == local_day(unsafe { GetLocalTime() }) {
        let clock = format!("{:02}:{:02}", time.wHour, time.wMinute);
        localized("Hoje às {hora}", "Today at {hora}", "Aujourd’hui à {hora}")
            .replace("{hora}", &clock)
    } else {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute
        )
    }
}

fn collect_captures(filter: Filter) -> Vec<Capture> {
    let mut folders = Vec::new();
    for (kind, video) in [
        (CaptureKind::Screenshot, false),
        (CaptureKind::Recording, true),
    ] {
        let default = capture_destination::default_folder(kind).ok();
        if let Ok(folder) = capture_destination::capture_folder_for_read(kind) {
            if default.as_ref() != Some(&folder) {
                folders.push((folder, video, false));
            }
        }
        if let Some(folder) = default {
            folders.push((folder, video, true));
        }
    }
    for id in [&FOLDERID_Desktop, &FOLDERID_Documents] {
        let folder = PathBuf::from(known(id, KF_FLAG_DONT_VERIFY));
        if folder.is_absolute()
            && !folders
                .iter()
                .any(|(path, video, _)| path == &folder && !video)
        {
            folders.push((folder, false, false));
        }
    }
    let removed = removed_entries();
    let mut entries = collect_from(index_path().as_deref(), folders);
    let app_contents = applications_path()
        .and_then(|path| fs::read_to_string(path).ok())
        .unwrap_or_default();
    let applications = application_index(&app_contents);
    for entry in &mut entries {
        if let Some(&app) = applications
            .get(&entry.path.to_string_lossy().to_lowercase())
            .filter(|app| !app.is_empty())
        {
            entry.application = Some(app.to_owned());
        }
    }
    entries.retain(|entry| {
        filter.includes(
            entry,
            removed
                .get(&entry.path.to_string_lossy().to_lowercase())
                .copied()
                .unwrap_or(false),
        )
    });
    entries
}

pub(super) fn restore_latest() {
    if let Some(entry) = collect_captures(Filter::All).into_iter().next() {
        restore_preview(&entry.path, entry.video);
    }
}

fn collect_from(index: Option<&Path>, folders: Vec<(PathBuf, bool, bool)>) -> Vec<Capture> {
    use std::os::windows::fs::MetadataExt;
    let mut found = BTreeMap::new();
    let mut add = |path: PathBuf, video: bool| {
        if !path.is_absolute() {
            return;
        }
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            return;
        };
        if !metadata.is_file() || metadata.len() == 0 {
            return;
        }
        let key = path.to_string_lossy().to_ascii_lowercase();
        let modified = metadata
            .created()
            .or_else(|_| metadata.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let time = local_time(metadata.creation_time());
        found.entry(key).or_insert_with(|| Capture {
            path,
            video,
            modified,
            timestamp: local_timestamp(time),
            local_day: local_day(time),
            application: None,
            duration: None,
            thumb: ThumbState::New,
        });
    };
    if let Some(Ok(contents)) = index.map(fs::read_to_string) {
        for line in contents.lines() {
            let path = PathBuf::from(line);
            if capture_extension(&path, false) || gif(&path) {
                add(path, false);
            } else if capture_extension(&path, true) {
                add(path, true);
            }
        }
    }
    for (folder, video, dedicated) in folders {
        if let Ok(files) = fs::read_dir(folder) {
            for file in files.flatten() {
                let path = file.path();
                let include = if dedicated {
                    capture_extension(&path, video)
                } else {
                    capture_name(&path, video)
                };
                if include {
                    add(path, video);
                }
            }
        }
    }
    let mut captures: Vec<_> = found.into_values().collect();
    captures.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| b.path.cmp(&a.path))
    });
    captures
}

fn start_worker(
    load: impl FnOnce() -> Vec<Capture> + Send + 'static,
) -> (
    Receiver<Vec<Capture>>,
    SyncSender<(usize, PathBuf, bool)>,
    Receiver<Thumbnails>,
) {
    let (list_tx, list_rx) = mpsc::channel();
    let (jobs_tx, jobs_rx) = mpsc::sync_channel::<(usize, PathBuf, bool)>(12);
    let (img_tx, img_rx) = mpsc::channel();
    std::thread::spawn(move || {
        if list_tx.send(load()).is_err() {
            return;
        }
        // The Shell's thumbnail provider returns decoded PNGs and real video frames.
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
        while let Ok((index, path, video)) = jobs_rx.recv() {
            let pixels = initialized
                .then(|| {
                    shell_thumbnail(
                        path.to_str()?,
                        430,
                        SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY,
                    )
                })
                .flatten();
            let duration = (initialized && video)
                .then(|| video_export::media_duration(&path))
                .flatten()
                .map(|seconds| format!("{}:{:02}", seconds / 60, seconds % 60));
            if img_tx.send((index, pixels, duration)).is_err() {
                break;
            }
        }
        if initialized {
            unsafe { CoUninitialize() };
        }
    });
    (list_rx, jobs_tx, img_rx)
}

pub(super) fn close() {
    if let Some(hwnd) = HISTORY.with(|state| state.borrow().as_ref().map(|view| view.hwnd)) {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

pub(super) fn close_quick() {
    if HISTORY.with_borrow(|slot| slot.as_ref().is_some_and(|view| view.quick.is_some())) {
        close();
    }
}

pub(super) fn show() {
    show_with(app2d::dark(), None, || collect_captures(Filter::All));
}

pub(super) fn show_quick(anchor: POINT) {
    show_with(app2d::dark(), Some(anchor), || {
        collect_captures(Filter::All)
    });
}

fn quick_rect(work: RECT, scale: f32, anchor: POINT) -> RECT {
    let margin = (8.0 * scale).round() as i32;
    let width = ((960.0 * scale) as i32).min((work.right - work.left - 2 * margin).max(1));
    let height = ((240.0 * scale) as i32).min((work.bottom - work.top - margin).max(1));
    let left = (anchor.x - width / 2).clamp(
        work.left + margin,
        (work.right - margin - width).max(work.left + margin),
    );
    let top = (anchor.y + (4.0 * scale).round() as i32)
        .clamp(work.top, (work.bottom - height).max(work.top));
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

fn show_with(
    dark: bool,
    anchor: Option<POINT>,
    load: impl FnOnce() -> Vec<Capture> + Send + 'static,
) {
    let quick = anchor.is_some();
    if let Some(already_quick) =
        HISTORY.with_borrow(|slot| slot.as_ref().map(|view| view.quick.is_some()))
    {
        close();
        if already_quick == quick {
            return;
        }
    }
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            style: CS_DBLCLKS,
            hInstance: instance,
            lpszClassName: WINDOW,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let mut cursor = POINT::default();
        if let Some(anchor) = anchor {
            cursor = anchor;
            cursor.y = cursor.y.saturating_sub(1);
        } else {
            let _ = GetCursorPos(&mut cursor);
        }
        let Some(monitor) = monitors()
            .into_iter()
            .find(|monitor| in_rc(&monitor.rc, cursor))
            .or_else(|| monitors().into_iter().next())
        else {
            return;
        };
        let work = monitor.work;
        let width = ((920.0 * monitor.sc) as i32).min(work.right - work.left);
        let height = ((320.0 * monitor.sc) as i32).min(work.bottom - work.top);
        let (x, y, width, height) = if let Some(anchor) = anchor {
            let rect = quick_rect(work, monitor.sc, anchor);
            (
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
            )
        } else {
            (
                work.left + (work.right - work.left - width) / 2,
                work.top + ((22.0 * monitor.sc) as i32).min(work.bottom - work.top - height),
                width,
                height,
            )
        };
        let title = wz(&localized(
            "Histórico de capturas",
            "Capture History",
            "Historique des captures",
        ));
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST
                | if quick {
                    WS_EX_NOREDIRECTIONBITMAP
                } else {
                    WINDOW_EX_STYLE(0)
                },
            WINDOW,
            pc(&title),
            if quick {
                WS_POPUP
            } else {
                WS_OVERLAPPEDWINDOW | WS_VSCROLL | WS_CLIPCHILDREN
            },
            x,
            y,
            width,
            height,
            None,
            None,
            instance,
            None,
        ) else {
            return;
        };
        let color = app2d::colorref;
        let (caption, ink, border) = if dark {
            (color(36, 37, 41), color(244, 244, 248), color(77, 79, 88))
        } else {
            (
                color(242, 243, 248),
                color(30, 34, 43),
                color(194, 198, 208),
            )
        };
        let theme = if dark {
            w!("DarkMode_Explorer")
        } else {
            w!("Explorer")
        };
        let _ = SetWindowTheme(hwnd, theme, PCWSTR::null());
        for (attr, value) in [
            (DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(dark)),
            (DWMWA_CAPTION_COLOR, caption.0),
            (DWMWA_TEXT_COLOR, ink.0),
            (DWMWA_BORDER_COLOR, border.0),
        ] {
            let _ = DwmSetWindowAttribute(hwnd, attr, (&value as *const u32).cast(), 4);
        }
        let (list, jobs, images) = start_worker(load);
        let glass = if quick {
            QuickGlass::create(hwnd, width, height)
        } else {
            None
        };
        if quick {
            if glass.is_none() {
                let style = GetWindowLongW(hwnd, GWL_EXSTYLE);
                SetWindowLongW(
                    hwnd,
                    GWL_EXSTYLE,
                    style & !(WS_EX_NOREDIRECTIONBITMAP.0 as i32),
                );
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
                );
            }
            let corner = if glass.is_some() {
                DWMWCP_DONOTROUND
            } else {
                DWMWCP_ROUND
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as *const c_void,
                4,
            );
            if glass.is_some() {
                let none: u32 = 0xFFFF_FFFE;
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_BORDER_COLOR,
                    (&none as *const u32).cast(),
                    4,
                );
            }
            #[cfg(not(test))]
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        } else {
            let _ = ShowScrollBar(hwnd, SB_VERT, false);
        }
        HISTORY.with(|state| {
            *state.borrow_mut() = Some(History {
                hwnd,
                entries: Vec::new(),
                list: Some(list),
                jobs,
                images,
                target: None,
                scroll: 0,
                wheel: 0,
                selected: None,
                clicked: None,
                cached: 0..0,
                refresh_requested: false,
                dark,
                filter: Filter::All,
                period: Period::All,
                application: Application::All,
                applications: Vec::new(),
                mode: View::Strip,
                copied: None,
                quick: quick.then_some(Quick {
                    glass,
                    ..Default::default()
                }),
                #[cfg(test)]
                fixture_scale: None,
            })
        });
        if !quick {
            capture_chrome::create(hwnd, instance, monitor.sc);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
            );
        }
        let _ = SetTimer(hwnd, TIMER, if quick { 15 } else { 45 }, None);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
        HISTORY.with_borrow_mut(|slot| {
            if let Some(glass) = slot
                .as_mut()
                .and_then(|view| view.quick.as_mut())
                .and_then(|quick| quick.glass.as_mut())
            {
                glass.shadow.update();
            }
        });
    }
}

impl History {
    fn row_height(&self) -> f32 {
        if self.mode == View::Grid {
            GRID_ROW
        } else {
            LIST_ROW
        }
    }

    fn set_view(&mut self, mode: View) {
        if self.mode != mode {
            self.mode = mode;
            self.scroll = 0;
        }
    }

    fn layout(&self) -> (f32, f32, f32, usize, f32) {
        let scale = (unsafe { GetDpiForWindow(self.hwnd) } as f32 / 96.0).max(1.0);
        #[cfg(test)]
        let scale = self.fixture_scale.unwrap_or(scale);
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut client);
        }
        let width = client.right as f32 / scale;
        let height = client.bottom as f32 / scale;
        let columns = if self.mode == View::Grid && width >= 440.0 {
            2
        } else {
            1
        };
        let card_width =
            ((width - 2.0 * PAD - (columns - 1) as f32 * GAP) / columns as f32).max(1.0);
        (scale, width, height, columns, card_width)
    }

    fn set_scroll(&mut self, scroll: i32) {
        if self.mode == View::Strip {
            self.scroll = 0;
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
            return;
        }
        let (_, _, height, columns, _) = self.layout();
        let content = self.entries.len().div_ceil(columns) as f32 * self.row_height() + PAD;
        let page = (height - HEADER).max(1.0) as i32;
        self.scroll = scroll.clamp(0, (content as i32 - page).max(0));
        let info = SCROLLINFO {
            cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS | SIF_DISABLENOSCROLL,
            nMax: content as i32 - 1,
            nPage: page as u32,
            nPos: self.scroll,
            ..Default::default()
        };
        unsafe {
            SetScrollInfo(self.hwnd, SB_VERT, &info, true);
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    fn strip_top(&self) -> f32 {
        if self.quick.is_some() {
            QUICK_TOP
        } else {
            STRIP_HEADER
        }
    }

    fn cells(&self, width: f32, height: f32) -> impl Iterator<Item = (usize, RectF)> {
        let position = self
            .quick
            .as_ref()
            .map_or(self.selected.unwrap_or(0) as f32, |quick| quick.position);
        strip_cells(
            width,
            height,
            self.strip_top(),
            self.entries.len(),
            position,
        )
    }

    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        let (scale, width, height, columns, card_width) = self.layout();
        if self.mode == View::Strip {
            let (x, y) = (x as f32 / scale, y as f32 / scale);
            if !contains(
                rf(PAD, self.strip_top(), width - PAD, height - STRIP_FOOTER),
                x,
                y,
            ) {
                return None;
            }
            return self
                .cells(width, height)
                .find(|(_, area)| contains(*area, x, y))
                .map(|(index, _)| index);
        }
        let x = x as f32 / scale - PAD;
        let client_y = y as f32 / scale;
        let y = client_y - HEADER + self.scroll as f32;
        if x < 0.0
            || client_y < HEADER
            || x % (card_width + GAP) >= card_width
            || y % self.row_height() >= self.row_height() - GAP
        {
            return None;
        }
        let col = (x / (card_width + GAP)) as usize;
        let index = (y / self.row_height()) as usize * columns + col;
        (col < columns && index < self.entries.len()).then_some(index)
    }

    fn filter_hit(&self, x: i32, y: i32) -> bool {
        let (scale, width, _, _, _) = self.layout();
        let (x, y) = (x as f32 / scale, y as f32 / scale);
        x >= width - PAD - 174.0 && x < width - PAD && (9.0..37.0).contains(&y)
    }

    fn view_button(&self, x: i32, y: i32) -> Option<View> {
        let (scale, width, _, _, _) = self.layout();
        let (x, y) = (x as f32 / scale, y as f32 / scale);
        let start = width - PAD - 282.0;
        if x < start || !(9.0..37.0).contains(&y) {
            return None;
        }
        View::ALL.get(((x - start) / 32.0) as usize).copied()
    }

    fn copy_button(&self, width: f32, height: f32) -> RectF {
        let top = if self.mode == View::Strip {
            height - 46.0
        } else {
            51.0
        };
        rf(width - PAD - 112.0, top, width - PAD, top + 28.0)
    }

    fn strip_navigation(&self, width: f32, height: f32) -> [RectF; 2] {
        let button = self.copy_button(width, height);
        let edge = if self.quick.is_some() {
            button.right
        } else {
            button.left - 8.0
        };
        [
            rf(edge - 68.0, button.top, edge - 36.0, button.bottom),
            rf(edge - 32.0, button.top, edge, button.bottom),
        ]
    }

    fn quick_action_at(&self, x: i32, y: i32) -> Option<(usize, QuickAction)> {
        let index = self.quick.as_ref()?.hover?;
        let entry = self.entries.get(index)?;
        let (scale, width, height, _, _) = self.layout();
        let (_, frame) = self.cells(width, height).find(|(row, _)| *row == index)?;
        quick_action_buttons(fitted_thumbnail(frame, entry), width, height - STRIP_FOOTER)
            .into_iter()
            .find(|(_, area)| contains(*area, x as f32 / scale, y as f32 / scale))
            .map(|(action, _)| (index, action))
    }

    fn select(&mut self, index: usize) {
        if self.entries.is_empty() {
            return;
        }
        let (_, _, height, cols, _) = self.layout();
        let index = index.min(self.entries.len() - 1);
        self.selected = Some(index);
        if self.mode == View::Strip {
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
            return;
        }
        let top = (index / cols) as f32 * self.row_height();
        let scroll = (self.scroll as f32).clamp(
            (top + self.row_height() - GAP - (height - HEADER)).min(top),
            top,
        );
        self.set_scroll(scroll as i32);
    }

    fn tick(&mut self) {
        use mpsc::TryRecvError;
        if let Some(quick) = self.quick.as_mut().filter(|quick| !quick.moved) {
            let target = self.selected.unwrap_or(0) as f32;
            let distance = target - quick.position;
            if distance != 0.0 {
                quick.position = if distance.abs() < 0.01 {
                    target
                } else {
                    quick.position + distance * 0.24
                };
                unsafe {
                    let _ = InvalidateRect(self.hwnd, None, false);
                }
            }
        }
        if std::mem::take(&mut self.refresh_requested) {
            let filter = self.filter;
            let (list, jobs, images) = start_worker(move || collect_captures(filter));
            self.list = Some(list);
            self.jobs = jobs;
            self.images = images;
        }
        if let Some(list) = &self.list {
            match list.try_recv() {
                Ok(mut entries) => {
                    if self.quick.is_none() {
                        self.applications = entries
                            .iter()
                            .filter_map(|entry| entry.application.as_ref())
                            .collect::<std::collections::BTreeSet<_>>()
                            .into_iter()
                            .map(|name| Application::Named(name.clone()))
                            .collect();
                        let now = SystemTime::now();
                        let today = local_day(unsafe { GetLocalTime() });
                        entries.retain(|entry| {
                            self.period.includes(entry, now, today)
                                && self.application.includes(entry)
                        });
                    }
                    let selected = self.selected.map(|index| &self.entries[index].path);
                    self.selected = selected
                        .and_then(|path| entries.iter().position(|entry| &entry.path == path));
                    self.entries = entries;
                    self.clicked = None;
                    if let Some(quick) = self.quick.as_mut() {
                        quick.hover = None;
                    }
                    if self.selected.is_none() && !self.entries.is_empty() {
                        self.selected = Some(0);
                    }
                    self.list = None;
                    self.cached = 0..0;
                    self.set_scroll(self.scroll);
                }
                Err(TryRecvError::Disconnected) => {
                    self.list = None;
                    self.set_scroll(self.scroll);
                }
                Err(TryRecvError::Empty) => return,
            }
        }
        if self
            .copied
            .as_ref()
            .is_some_and(|(_, until)| Instant::now() >= *until)
        {
            self.copied = None;
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
        let (_, width, height, cols, _) = self.layout();
        let (first, last) = if self.mode == View::Strip {
            let mut cells = self.cells(width, height);
            cells.next().map_or((0, 0), |(first, _)| {
                (first, cells.last().map_or(first, |(last, _)| last) + 1)
            })
        } else {
            let first = (self.scroll as f32 / self.row_height()) as usize * cols;
            let last = (first
                + ((height - HEADER).max(0.0) / self.row_height()).ceil() as usize * cols
                + cols)
                .min(self.entries.len());
            (first, last)
        };
        let nearby = first.saturating_sub(3 * cols)..(last + 3 * cols).min(self.entries.len());
        let mut dirty = false;
        while let Ok((index, data, duration)) = self.images.try_recv() {
            self.entries[index].duration = duration;
            self.entries[index].thumb = match data {
                Some(pixels) if nearby.contains(&index) => ThumbState::Ready(pixels, None),
                Some(_) => ThumbState::New,
                None => ThumbState::Failed,
            };
            dirty |= (first..last).contains(&index);
        }
        for index in self.cached.clone() {
            if !nearby.contains(&index)
                && matches!(self.entries[index].thumb, ThumbState::Ready(..))
            {
                self.entries[index].thumb = ThumbState::New;
            }
        }
        self.cached = nearby;
        for index in first..last {
            let entry = &mut self.entries[index];
            if matches!(entry.thumb, ThumbState::New)
                && self
                    .jobs
                    .try_send((index, entry.path.clone(), entry.video))
                    .is_ok()
            {
                entry.thumb = ThumbState::Pending;
            }
        }
        if dirty {
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    unsafe fn hwnd_target(&mut self, size: D2D_SIZE_U, scale: f32) -> Option<ID2D1RenderTarget> {
        if self.target.is_none() {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: scale * 96.0,
                dpiY: scale * 96.0,
                ..Default::default()
            };
            self.target = d2d()
                .CreateHwndRenderTarget(
                    &props,
                    &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                        hwnd: self.hwnd,
                        pixelSize: size,
                        presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                    },
                )
                .ok();
        }
        let target = self.target.as_ref()?;
        if target.GetPixelSize() != size {
            let _ = target.Resize(&size);
        }
        target.SetDpi(scale * 96.0, scale * 96.0);
        target.cast().ok()
    }

    unsafe fn draw(&mut self) {
        let (scale, width, height, _, _) = self.layout();
        let size = D2D_SIZE_U {
            width: (width * scale).round() as u32,
            height: (height * scale).round() as u32,
        };
        if size.width == 0 || size.height == 0 {
            return;
        }
        let failed = if let Some(glass) = self.quick.as_mut().and_then(|quick| quick.glass.as_mut())
        {
            glass.resize(self.hwnd, size);
            let backdrop = glass.backdrop;
            let Some(dc) = glass.gfx.begin(scale * 96.0) else {
                return;
            };
            if let Ok(rt) = dc.cast::<ID2D1RenderTarget>() {
                self.draw_body(&rt, true, backdrop);
            }
            self.quick
                .as_ref()
                .and_then(|quick| quick.glass.as_ref())
                .is_some_and(|glass| glass.gfx.end().is_err())
        } else {
            let Some(rt) = self.hwnd_target(size, scale) else {
                return;
            };
            rt.BeginDraw();
            self.draw_body(&rt, false, false);
            rt.EndDraw(None, None).is_err()
        };
        if failed {
            self.target = None;
            for entry in &mut self.entries {
                if let ThumbState::Ready(_, bmp) = &mut entry.thumb {
                    *bmp = None;
                }
            }
        }
    }

    unsafe fn draw_body(&mut self, rt: &ID2D1RenderTarget, composed: bool, backdrop: bool) {
        let (scale, width, height, cols, card_width) = self.layout();
        let quick = self.quick.is_some();
        let (base, card, preview, ink, muted) = if quick && self.dark {
            (
                col(0.0, 0.0, 0.0, 0.0),
                col(1.0, 1.0, 1.0, 0.10),
                col(0.0, 0.0, 0.0, 0.20),
                col(1.0, 1.0, 1.0, 0.94),
                col(1.0, 1.0, 1.0, 0.63),
            )
        } else if quick {
            (
                col(0.0, 0.0, 0.0, 0.0),
                col(1.0, 1.0, 1.0, 0.60),
                col(0.0, 0.0, 0.0, 0.085),
                col(0.09, 0.08, 0.075, 0.96),
                col(0.09, 0.08, 0.075, 0.63),
            )
        } else if self.dark {
            (
                rgb(27, 28, 31, 1.0),
                rgb(39, 40, 45, 1.0),
                rgb(17, 18, 21, 1.0),
                rgb(244, 244, 248, 1.0),
                rgb(173, 175, 186, 1.0),
            )
        } else {
            (
                rgb(245, 246, 249, 1.0),
                rgb(255, 255, 255, 1.0),
                rgb(226, 229, 236, 1.0),
                rgb(30, 34, 43, 1.0),
                rgb(86, 93, 109, 1.0),
            )
        };
        let Ok(brush) = rt.CreateSolidColorBrush(&ink, None) else {
            return;
        };
        let head = app2d::fmt_w(20.0, DWRITE_FONT_WEIGHT_SEMI_BOLD);
        let label = app2d::fmt(11.0);
        let regular = app2d::fmt(13.0);
        let play = app2d::fmt_w(18.0, DWRITE_FONT_WEIGHT_MEDIUM);
        if quick {
            let tint = if self.dark {
                col(0.17, 0.165, 0.165, if backdrop { 0.79 } else { 1.0 })
            } else {
                col(0.95, 0.945, 0.94, if backdrop { 0.73 } else { 1.0 })
            };
            if composed {
                rt.Clear(Some(&col(0.0, 0.0, 0.0, 0.0)));
                brush.SetColor(&tint);
                rt.FillRoundedRectangle(
                    &rr(rf(0.0, 0.0, width, height), QUICK_RADIUS, QUICK_RADIUS),
                    &brush,
                );
            } else {
                rt.Clear(Some(&tint));
            }
        } else {
            rt.Clear(Some(&base));
        }
        if self.quick.is_none() {
            let title = localized("Histórico", "History", "Historique");
            text(
                rt,
                &brush,
                &title,
                &head,
                rf(
                    88.0,
                    1.0,
                    (width - PAD - 286.0).max(89.0),
                    capture_chrome::HEIGHT,
                ),
                ink,
                LEAD,
            );
            let filter = rf(width - PAD - 174.0, 9.0, width - PAD, 37.0);
            brush.SetColor(&card);
            rt.FillRoundedRectangle(&rr(filter, 8.0, 8.0), &brush);
            text(
                rt,
                &brush,
                &format!(
                    "{}  ▾",
                    if self.period != Period::All || self.application != Application::All {
                        localized("Filtros ativos", "Filters active", "Filtres actifs")
                    } else {
                        self.filter.label()
                    }
                ),
                &regular,
                filter,
                ink,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            brush.SetColor(&if self.dark {
                rgb(61, 62, 70, 1.0)
            } else {
                rgb(219, 221, 229, 1.0)
            });
            rt.DrawLine(
                pt(0.0, capture_chrome::HEIGHT),
                pt(width, capture_chrome::HEIGHT),
                &brush,
                1.0,
                None,
            );
            let tab_x = width - PAD - 282.0;
            let icons = app2d::fmt_full(
                15.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                false,
                Some("Segoe MDL2 Assets"),
            );
            for (index, (icon, mode)) in ["", "\u{E80A}", "\u{EA37}"]
                .into_iter()
                .zip(View::ALL)
                .enumerate()
            {
                let x = tab_x + index as f32 * 32.0;
                let area = rf(x, 9.0, x + 32.0, 37.0);
                brush.SetColor(&if self.mode == mode {
                    rgb(29, 111, 234, 1.0)
                } else {
                    card
                });
                rt.FillRoundedRectangle(&rr(area, 7.0, 7.0), &brush);
                let ink = if self.mode == mode {
                    rgb(255, 255, 255, 1.0)
                } else {
                    ink
                };
                if mode == View::Strip {
                    brush.SetColor(&ink);
                    for (left, top, width, height) in [
                        (7.0, 11.0, 4.0, 7.0),
                        (12.5, 9.0, 7.0, 11.0),
                        (21.0, 11.0, 4.0, 7.0),
                    ] {
                        rt.DrawRectangle(
                            &rf(
                                x + left,
                                area.top + top,
                                x + left + width,
                                area.top + top + height,
                            ),
                            &brush,
                            1.0,
                            None,
                        );
                    }
                } else {
                    text(
                        rt,
                        &brush,
                        icon,
                        &icons,
                        area,
                        ink,
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                    );
                }
            }
        }
        let strip = self.mode == View::Strip;
        if !strip {
            let section = localized("Recentes", "Recent captures", "Captures récentes");
            text(
                rt,
                &brush,
                &section,
                &regular,
                rf(PAD, 49.0, width - PAD - 116.0, HEADER - 7.0),
                muted,
                LEAD,
            );
        }
        if self.entries.is_empty() {
            let message = if self.list.is_some() {
                localized("Carregando…", "Loading…", "Chargement…")
            } else if self.period != Period::All || self.application != Application::All {
                localized(
                    "Nenhuma captura corresponde aos filtros",
                    "No captures match the filters",
                    "Aucune capture ne correspond aux filtres",
                )
            } else {
                localized(
                    "Nenhuma captura salva",
                    "No saved captures",
                    "Aucune capture enregistrée",
                )
            };
            text(
                rt,
                &brush,
                &message,
                &regular,
                rf(PAD, HEADER, width - PAD, height),
                muted,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
        let clip = if strip {
            rf(
                PAD,
                self.strip_top(),
                width - PAD,
                (height - STRIP_FOOTER).max(self.strip_top()),
            )
        } else {
            rf(0.0, HEADER, width, height.max(HEADER))
        };
        rt.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
        let row_height = self.row_height();
        let grid = self.mode == View::Grid;
        let frames: Vec<_> = if strip {
            self.cells(width, height).collect()
        } else {
            let first = (self.scroll as f32 / row_height) as usize * cols;
            (first..self.entries.len())
                .map(|index| {
                    let x = PAD + (index % cols) as f32 * (card_width + GAP);
                    let y = HEADER + (index / cols) as f32 * row_height - self.scroll as f32;
                    (index, rf(x, y, x + card_width, y + row_height - GAP))
                })
                .take_while(|(_, area)| area.top < height)
                .collect()
        };
        for (index, area) in frames {
            let entry = &mut self.entries[index];
            let (x, y) = (area.left, area.top);
            let frame = if strip {
                area
            } else if grid {
                rf(x, y, x + card_width, y + 145.0)
            } else {
                rf(x, y, x + 88.0, area.bottom)
            };
            if !strip && !grid && self.selected == Some(index) {
                brush.SetColor(&card);
                rt.FillRoundedRectangle(&rr(area, 7.0, 7.0), &brush);
            }
            let radius = if quick { 11.0 } else { 6.0 };
            if !quick || !matches!(entry.thumb, ThumbState::Ready(..)) {
                brush.SetColor(&preview);
                rt.FillRoundedRectangle(&rr(frame, radius, radius), &brush);
            }
            let mut image_frame = frame;
            if let ThumbState::Ready((w, h, px), bmp) = &mut entry.thumb {
                if bmp.is_none() {
                    let props = D2D1_BITMAP_PROPERTIES {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_IGNORE,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                    };
                    *bmp = rt
                        .CreateBitmap(
                            D2D_SIZE_U {
                                width: *w,
                                height: *h,
                            },
                            Some(px.as_ptr().cast()),
                            *w * 4,
                            &props,
                        )
                        .ok();
                }
                if let Some(bitmap) = bmp.as_ref() {
                    let fit = ((frame.right - frame.left) / *w as f32)
                        .min((frame.bottom - frame.top) / *h as f32);
                    let (hw, hh) = (*w as f32 * fit / 2.0, *h as f32 * fit / 2.0);
                    let (mx, my) = (
                        (frame.left + frame.right) / 2.0,
                        (frame.top + frame.bottom) / 2.0,
                    );
                    if let Ok(brush) = rt.CreateBitmapBrush(bitmap, None, None) {
                        let destination = rf(mx - hw, my - hh, mx + hw, my + hh);
                        image_frame = destination;
                        brush.SetTransform(&mat::mul(
                            &mat::scale(fit, fit, 0.0, 0.0),
                            &mat::trans(destination.left, destination.top),
                        ));
                        brush.SetInterpolationMode(D2D1_BITMAP_INTERPOLATION_MODE_LINEAR);
                        rt.FillRoundedRectangle(&rr(destination, radius, radius), &brush);
                    }
                }
            }
            if entry.video {
                let badge_w = entry
                    .duration
                    .as_ref()
                    .map_or(26.0, |time| text_w(time, &label) + 35.0);
                let badge_frame = if quick { image_frame } else { frame };
                let badge = rf(
                    badge_frame.right - badge_w - 6.0,
                    badge_frame.bottom - 30.0,
                    badge_frame.right - 6.0,
                    badge_frame.bottom - 6.0,
                );
                brush.SetColor(&col(0.0, 0.0, 0.0, 0.74));
                rt.FillRoundedRectangle(&rr(badge, 6.0, 6.0), &brush);
                let caption = entry
                    .duration
                    .as_ref()
                    .map_or_else(|| "▶".to_owned(), |time| format!("▶  {time}"));
                text(
                    rt,
                    &brush,
                    &caption,
                    &label,
                    badge,
                    rgb(255, 255, 255, 1.0),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
            } else if matches!(entry.thumb, ThumbState::Failed) {
                text(
                    rt,
                    &brush,
                    if gif(&entry.path) {
                        "GIF"
                    } else if entry
                        .path
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
                    {
                        "PNG"
                    } else {
                        "JPEG"
                    },
                    &regular,
                    frame,
                    muted,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
            }
            if !strip {
                let (left, top) = if grid {
                    (x + 2.0, frame.bottom + 5.0)
                } else {
                    (frame.right + 12.0, y + 4.0)
                };
                draw_caption(
                    rt,
                    &brush,
                    entry,
                    rf(left, top, area.right - 4.0, top + 35.0),
                    ink,
                    muted,
                );
            }
            if quick && self.selected == Some(index) {
                let outline = inflate(image_frame, 2.0);
                brush.SetColor(&if self.dark {
                    col(1.0, 1.0, 1.0, 0.32)
                } else {
                    col(1.0, 1.0, 1.0, 0.86)
                });
                rt.DrawRoundedRectangle(
                    &rr(outline, radius + 2.0, radius + 2.0),
                    &brush,
                    1.5,
                    None,
                );
                vidro::borda(
                    rt,
                    outline,
                    radius + 2.0,
                    1.0 / scale,
                    self.dark,
                    0.9,
                    true,
                    1.0,
                    -1.0,
                    -1.0,
                );
            } else if self.selected == Some(index) {
                let outline = if grid { frame } else { area };
                brush.SetColor(&rgb(45, 133, 255, 1.0));
                rt.DrawRoundedRectangle(&rr(inflate(outline, -1.0), 7.0, 7.0), &brush, 2.0, None);
            }
            if let Some(quick) = self
                .quick
                .as_ref()
                .filter(|quick| quick.hover == Some(index) && !quick.moved)
            {
                let buttons = quick_action_buttons(
                    fitted_thumbnail(frame, entry),
                    width,
                    height - STRIP_FOOTER,
                );
                let glyph = app2d::fmt_full(
                    14.0,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    false,
                    Some("Segoe MDL2 Assets"),
                );
                for (action, area) in buttons {
                    let enabled = action.enabled(entry);
                    let hot = quick.hot_action == Some(action) && enabled;
                    brush.SetColor(&col(0.13, 0.12, 0.12, if hot { 0.88 } else { 0.68 }));
                    rt.FillRoundedRectangle(&rr(area, 12.5, 12.5), &brush);
                    vidro::borda(
                        rt,
                        area,
                        12.5,
                        1.0 / scale,
                        true,
                        0.8,
                        true,
                        1.0,
                        -1.0,
                        -1.0,
                    );
                    let copied = action == QuickAction::Copy
                        && self
                            .copied
                            .as_ref()
                            .is_some_and(|(path, _)| path == &entry.path);
                    text(
                        rt,
                        &brush,
                        if copied { "\u{E73E}" } else { action.glyph() },
                        &glyph,
                        area,
                        col(1.0, 1.0, 1.0, if enabled { 1.0 } else { 0.36 }),
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                    );
                }
            }
        }
        rt.PopAxisAlignedClip();
        if let Some((index, entry)) = self
            .selected
            .and_then(|index| self.entries.get(index).map(|entry| (index, entry)))
        {
            let button = self.copy_button(width, height);
            if strip {
                if !quick {
                    brush.SetColor(&preview);
                    rt.DrawLine(
                        pt(PAD, height - 58.0),
                        pt(width - PAD, height - 58.0),
                        &brush,
                        1.0,
                        None,
                    );
                }
                draw_caption(
                    rt,
                    &brush,
                    entry,
                    rf(
                        PAD,
                        button.top - 4.0,
                        button.left - 89.0,
                        button.bottom + 3.0,
                    ),
                    ink,
                    muted,
                );
                for (i, area) in self.strip_navigation(width, height).into_iter().enumerate() {
                    let enabled = if i == 0 {
                        index + 1 < self.entries.len()
                    } else {
                        index > 0
                    };
                    if quick {
                        tahoe::capsule(
                            rt,
                            &brush,
                            area,
                            -1.0,
                            self.dark,
                            if enabled { 1.0 } else { 0.0 },
                        );
                    } else {
                        brush.SetColor(&card);
                        rt.FillRoundedRectangle(&rr(area, 7.0, 7.0), &brush);
                    }
                    text(
                        rt,
                        &brush,
                        if i == 0 { "‹" } else { "›" },
                        &play,
                        area,
                        if enabled { ink } else { muted },
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                    );
                }
            }
            if let Some(quick) = &self.quick {
                if let Some(action) = quick.hot_action {
                    let area = rf(width / 2.0, button.top, width - PAD - 82.0, button.bottom);
                    text(
                        rt,
                        &brush,
                        &action.label(),
                        &label,
                        area,
                        muted,
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                    );
                }
            } else {
                let copied = self
                    .copied
                    .as_ref()
                    .is_some_and(|(path, _)| path == &entry.path);
                let label = if copied {
                    localized("Copiado", "Copied", "Copié")
                } else {
                    tr("Copiar")
                };
                brush.SetColor(&rgb(29, 111, 234, 1.0));
                rt.FillRoundedRectangle(&rr(button, 7.0, 7.0), &brush);
                text(
                    rt,
                    &brush,
                    &label,
                    &regular,
                    button,
                    rgb(255, 255, 255, 1.0),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
            }
        }
        if quick {
            vidro::borda(
                rt,
                rf(0.0, 0.0, width, height),
                QUICK_RADIUS,
                1.0 / scale,
                self.dark,
                1.0,
                false,
                1.0,
                -1.0,
                -1.0,
            );
        }
    }

    fn open(&mut self, index: usize) -> Option<(PathBuf, bool)> {
        let entry = &self.entries[index];
        if entry.path.is_file() {
            return Some((entry.path.clone(), entry.video));
        }
        self.refresh_requested = true;
        None
    }
}

fn draw_caption(
    rt: &ID2D1RenderTarget,
    brush: &ID2D1SolidColorBrush,
    entry: &Capture,
    area: RectF,
    ink: Cor,
    muted: Cor,
) {
    let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
    text(
        rt,
        brush,
        &name,
        &app2d::fmt(13.0),
        rf(area.left, area.top, area.right, area.top + 18.0),
        ink,
        LEAD,
    );
    let time = if let Some(app) = &entry.application {
        format!("{} · {app}", entry.timestamp)
    } else {
        entry.timestamp.clone()
    };
    text(
        rt,
        brush,
        &time,
        &app2d::fmt(11.0),
        rf(area.left, area.top + 18.0, area.right, area.bottom),
        muted,
        LEAD,
    );
}

pub(super) fn copied(path: &str) {
    HISTORY.with_borrow_mut(|slot| {
        if let Some(view) = slot.as_mut() {
            view.copied = Some((PathBuf::from(path), Instant::now() + Duration::from_secs(2)));
            unsafe {
                let _ = InvalidateRect(view.hwnd, None, false);
            }
        }
    });
}

fn copy(path: &Path) {
    let path = path.to_string_lossy();
    if let Err(error) = queue_thumbnail_copy(path.to_string()) {
        thumbnail_copy_error(&path, &error);
    }
}

fn run_quick_action(hwnd: HWND, index: usize, action: QuickAction) {
    let entry = HISTORY.with_borrow(|slot| {
        let entry = slot.as_ref()?.entries.get(index)?;
        action
            .enabled(entry)
            .then(|| (entry.path.clone(), entry.video))
    });
    let Some((path, video)) = entry else { return };
    match action {
        QuickAction::Open => {
            close();
            shell_open(&path.to_string_lossy(), None);
        }
        QuickAction::Copy => copy(&path),
        QuickAction::Edit => {
            close();
            open_preview(&path.to_string_lossy(), video);
        }
        QuickAction::Recycle => {
            HISTORY.with_borrow_mut(|slot| {
                if let Some(quick) = slot.as_mut().and_then(|view| view.quick.as_mut()) {
                    quick.menu = true;
                }
            });
            let done = recycle_capture(hwnd, &path, video);
            HISTORY.with_borrow_mut(|slot| {
                if let Some(view) = slot.as_mut() {
                    if let Some(quick) = view.quick.as_mut() {
                        quick.menu = false;
                    }
                    view.refresh_requested |= done;
                }
            });
        }
    }
}

unsafe fn filters_menu(hwnd: HWND, point: POINT) {
    const PERIOD_ID: i32 = 10;
    const APP_ID: i32 = 20;
    let Some((filter, period, application, names)) = HISTORY.with_borrow(|slot| {
        slot.as_ref().map(|view| {
            (
                view.filter,
                view.period,
                view.application.clone(),
                view.applications.clone(),
            )
        })
    }) else {
        return;
    };
    let mut apps = vec![Application::All, Application::Unknown];
    apps.extend(names);
    if !apps.contains(&application) {
        apps.push(application.clone());
    }
    let mut items = Filter::ALL
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            ctxmenu::Item::new(item.label(), index as i32 + 1).checked(item == filter)
        })
        .collect::<Vec<_>>();
    items.push(ctxmenu::Item::sep());
    items.push(
        ctxmenu::Item::new(localized("Período", "Date range", "Période"), 0).sub(
            Period::ALL
                .into_iter()
                .enumerate()
                .map(|(i, value)| {
                    ctxmenu::Item::new(value.label(), PERIOD_ID + i as i32).checked(value == period)
                })
                .collect(),
        ),
    );
    items.push(
        ctxmenu::Item::new(localized("Aplicativo", "Application", "Application"), 0).sub(
            apps.iter()
                .enumerate()
                .map(|(i, value)| {
                    ctxmenu::Item::new(value.label(), APP_ID + i as i32)
                        .checked(*value == application)
                })
                .collect(),
        ),
    );
    let command = ctxmenu::show_items(hwnd, point, &items);
    let next_filter = Filter::ALL
        .get(command.wrapping_sub(1) as usize)
        .copied()
        .unwrap_or(filter);
    let next_period = Period::ALL
        .get(command.wrapping_sub(PERIOD_ID) as usize)
        .copied()
        .unwrap_or(period);
    let next_app = apps
        .get(command.wrapping_sub(APP_ID) as usize)
        .unwrap_or(&application);
    if next_filter == filter && next_period == period && *next_app == application {
        return;
    }
    HISTORY.with_borrow_mut(|slot| {
        if let Some(view) = slot.as_mut() {
            view.filter = next_filter;
            view.period = next_period;
            view.application = next_app.clone();
            view.selected = None;
            view.refresh_requested = true;
            view.set_scroll(0);
        }
    });
}

unsafe fn entry_menu(hwnd: HWND, point: POINT, row: Option<usize>) {
    let Some((path, video, removed)) = HISTORY.with_borrow_mut(|slot| {
        let view = slot.as_mut()?;
        let index = row.or(view.selected)?;
        view.select(index);
        let entry = view.entries.get(index)?;
        Some((
            entry.path.clone(),
            entry.video,
            view.filter == Filter::Removed,
        ))
    }) else {
        return;
    };
    let animated = gif(&path);
    let remove = if removed {
        localized(
            "Repor no histórico",
            "Restore to History",
            "Rétablir dans l’historique",
        )
    } else {
        localized(
            "Retirar do histórico",
            "Remove from History",
            "Retirer de l’historique",
        )
    };
    let items = [
        ctxmenu::Item::new(
            if animated {
                localized("Reproduzir GIF", "Play GIF", "Lire le GIF")
            } else {
                tr("Abrir")
            },
            1,
        ),
        ctxmenu::Item::new(tr("Copiar"), 6),
        ctxmenu::Item::new(
            localized(
                "Mostrar miniatura novamente",
                "Show Floating Thumbnail Again",
                "Afficher de nouveau la miniature",
            ),
            2,
        ),
        ctxmenu::Item::new(
            localized(
                "Fixar imagem na tela",
                "Pin Image on Screen",
                "Épingler l’image à l’écran",
            ),
            3,
        )
        .disabled(video || animated),
        ctxmenu::Item::new(
            localized(
                "Informações do arquivo",
                "File Information",
                "Informations sur le fichier",
            ),
            5,
        ),
        ctxmenu::Item::sep(),
        ctxmenu::Item::new(remove, 4),
    ];
    HISTORY.with_borrow_mut(|slot| {
        if let Some(quick) = slot.as_mut().and_then(|view| view.quick.as_mut()) {
            quick.menu = true;
        }
    });
    let command = ctxmenu::show_items(hwnd, point, &items);
    HISTORY.with_borrow_mut(|slot| {
        if let Some(quick) = slot.as_mut().and_then(|view| view.quick.as_mut()) {
            quick.menu = false;
        }
    });
    match command {
        1 => {
            close();
            open_preview(&path.to_string_lossy(), video);
        }
        2 => {
            close();
            restore_preview(&path, video);
        }
        3 => {
            close();
            pinned_image::show(&path);
        }
        5 => capture_properties(hwnd, &path),
        6 => copy(&path),
        4 => match set_removed(&path, !removed) {
            Ok(()) => HISTORY.with_borrow_mut(|slot| {
                if let Some(view) = slot.as_mut() {
                    view.refresh_requested = true;
                }
            }),
            Err(error) => recording_error(&error.to_string()),
        },
        _ => {}
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let quick_panel = GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_POPUP.0 != 0;
    if quick_panel {
        match message {
            WM_NCCALCSIZE | WM_NCHITTEST | WM_GETMINMAXINFO => {
                return DefWindowProcW(hwnd, message, wparam, lparam)
            }
            WM_ACTIVATE if wparam.0 & 0xFFFF == WA_INACTIVE as usize => {
                let keep = HISTORY.with_borrow(|slot| {
                    slot.as_ref()
                        .and_then(|view| view.quick.as_ref())
                        .is_some_and(|quick| quick.menu)
                });
                if !keep {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                return LRESULT(0);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let started = HISTORY.with_borrow_mut(|slot| {
                    let Some(view) = slot.as_mut() else {
                        return false;
                    };
                    let (x, y) = (get_x_lparam(lparam), get_y_lparam(lparam));
                    if view.hit(x, y).is_none() && view.quick_action_at(x, y).is_none() {
                        return false;
                    }
                    let scale = view.layout().0;
                    let quick = view.quick.as_mut().unwrap();
                    quick.drag = Some((x as f32 / scale, quick.position));
                    true
                });
                if started {
                    SetCapture(hwnd);
                }
                return LRESULT(0);
            }
            WM_MOUSEMOVE | WM_MOUSELEAVE => {
                if message == WM_MOUSEMOVE {
                    let mut tracking = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        ..Default::default()
                    };
                    let _ = TrackMouseEvent(&mut tracking);
                }
                HISTORY.with_borrow_mut(|slot| {
                    let Some(view) = slot.as_mut() else { return };
                    let (x, y) = (get_x_lparam(lparam), get_y_lparam(lparam));
                    let hovered = (message == WM_MOUSEMOVE)
                        .then(|| view.quick_action_at(x, y))
                        .flatten();
                    let index = if message == WM_MOUSEMOVE {
                        hovered.map(|(index, _)| index).or_else(|| view.hit(x, y))
                    } else {
                        None
                    };
                    let scale = view.layout().0;
                    let quick = view.quick.as_mut().unwrap();
                    if let Some((origin, start)) = quick.drag.filter(|_| message == WM_MOUSEMOVE) {
                        let delta = x as f32 / scale - origin;
                        if quick.moved || delta.abs() > 5.0 {
                            quick.moved = true;
                            quick.position = (start + delta / 130.0)
                                .clamp(0.0, view.entries.len().saturating_sub(1) as f32);
                            view.selected = Some(quick.position.round() as usize);
                            view.copied = None;
                        }
                    }
                    let action = hovered.map(|(_, action)| action);
                    if index != quick.hover || action != quick.hot_action || quick.moved {
                        quick.hover = index;
                        quick.hot_action = action;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                });
                return LRESULT(0);
            }
            WM_LBUTTONUP | WM_CAPTURECHANGED => {
                let dragged = HISTORY.with_borrow_mut(|slot| {
                    slot.as_mut()
                        .and_then(|view| view.quick.as_mut())
                        .is_some_and(|quick| {
                            quick.drag = None;
                            std::mem::take(&mut quick.moved)
                        })
                });
                if message == WM_CAPTURECHANGED {
                    return LRESULT(0);
                }
                if GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
                if dragged {
                    return LRESULT(0);
                }
                let hit = HISTORY.with_borrow(|slot| {
                    slot.as_ref()?
                        .quick_action_at(get_x_lparam(lparam), get_y_lparam(lparam))
                });
                if let Some((index, action)) = hit {
                    run_quick_action(hwnd, index, action);
                    return LRESULT(0);
                }
            }
            _ => {}
        }
    }
    if matches!(message, WM_LBUTTONUP | WM_CONTEXTMENU | WM_KEYDOWN) {
        let mut point = POINT {
            x: get_x_lparam(lparam),
            y: get_y_lparam(lparam),
        };
        let control = message == WM_KEYDOWN && GetKeyState(VK_CONTROL.0 as i32) < 0;
        if message == WM_LBUTTONUP {
            HISTORY.with_borrow_mut(|slot| {
                if let Some(view) = slot.as_mut() {
                    view.clicked = None;
                }
            });
        }
        let mode = HISTORY.with_borrow(|slot| {
            let view = slot.as_ref()?;
            if view.quick.is_some() {
                return None;
            }
            if message == WM_KEYDOWN && !control && wparam.0 == b'G' as usize {
                return Some(if view.mode == View::List {
                    View::Grid
                } else {
                    View::List
                });
            }
            (message == WM_LBUTTONUP)
                .then(|| view.view_button(point.x, point.y))
                .flatten()
        });
        if let Some(mode) = mode {
            HISTORY.with_borrow_mut(|slot| {
                if let Some(view) = slot.as_mut() {
                    view.set_view(mode);
                }
            });
            let _ = ShowScrollBar(hwnd, SB_VERT, mode != View::Strip);
            HISTORY.with_borrow_mut(|slot| {
                if let Some(view) = slot.as_mut() {
                    view.set_scroll(view.scroll);
                    if let Some(selected) = view.selected {
                        view.select(selected);
                    }
                }
            });
            return LRESULT(0);
        }
        let path_to_copy = HISTORY.with_borrow(|slot| {
            let view = slot.as_ref()?;
            let (scale, width, height, _, _) = view.layout();
            let (x, y) = (point.x as f32 / scale, point.y as f32 / scale);
            let click = !quick_panel
                && message == WM_LBUTTONUP
                && contains(view.copy_button(width, height), x, y);
            if click || (control && wparam.0 == b'C' as usize) {
                return view
                    .selected
                    .and_then(|index| view.entries.get(index))
                    .map(|entry| entry.path.clone());
            }
            None
        });
        if let Some(path) = path_to_copy {
            copy(&path);
            return LRESULT(0);
        }
        let filter_click = message == WM_LBUTTONUP
            && HISTORY.with_borrow(|slot| {
                slot.as_ref()
                    .is_some_and(|view| view.filter_hit(point.x, point.y))
            });
        if !quick_panel
            && (filter_click || message == WM_KEYDOWN && !control && wparam.0 == b'F' as usize)
        {
            if !filter_click {
                let mut client = RECT::default();
                let _ = GetClientRect(hwnd, &mut client);
                let dpi = GetDpiForWindow(hwnd).max(96) as i32;
                point = POINT {
                    x: client.right - 192 * dpi / 96,
                    y: 42 * dpi / 96,
                };
            }
            let _ = ClientToScreen(hwnd, &mut point);
            filters_menu(hwnd, point);
            return LRESULT(0);
        }
        if message == WM_CONTEXTMENU {
            if lparam.0 == -1 {
                let mut bounds = RECT::default();
                let _ = GetWindowRect(hwnd, &mut bounds);
                entry_menu(
                    hwnd,
                    POINT {
                        x: bounds.left + 42,
                        y: bounds.top + 84,
                    },
                    None,
                );
            } else {
                let mut client = point;
                let _ = ScreenToClient(hwnd, &mut client);
                if let Some(row) = HISTORY
                    .with_borrow(|slot| slot.as_ref().and_then(|view| view.hit(client.x, client.y)))
                {
                    entry_menu(hwnd, point, Some(row));
                }
            }
            return LRESULT(0);
        }
    }
    match message {
        WM_NCCALCSIZE => return capture_chrome::nccalc(hwnd, wparam, lparam),
        WM_GETMINMAXINFO => {
            let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
            let limits = &mut *(lparam.0 as *mut MINMAXINFO);
            limits.ptMinTrackSize.x = (445.0 * scale) as i32;
            limits.ptMinTrackSize.y = (235.0 * scale) as i32;
        }
        WM_NCHITTEST => {
            if let Some((scale, width, _, _, _)) =
                HISTORY.with_borrow(|slot| slot.as_ref().map(History::layout))
            {
                return capture_chrome::hit(hwnd, wparam, lparam, scale, width - PAD - 286.0);
            }
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        WM_COMMAND if capture_chrome::command(hwnd, wparam) => {}
        WM_DRAWITEM => {
            let dark = HISTORY.with_borrow(|slot| slot.as_ref().is_some_and(|view| view.dark));
            let base = if dark {
                app2d::colorref(27, 28, 31)
            } else {
                app2d::colorref(245, 246, 249)
            };
            if capture_chrome::draw(
                &*(lparam.0 as *const comum::windows::Win32::UI::Controls::DRAWITEMSTRUCT),
                base,
            ) {
                return LRESULT(1);
            }
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER);
            if let Some(view) = HISTORY.with_borrow_mut(Option::take) {
                if let Some(mut glass) = view.quick.and_then(|quick| quick.glass) {
                    if let Ok(rt) = glass.gfx.dc.cast::<ID2D1RenderTarget>() {
                        vidro::release_target(&rt);
                    }
                    glass.shadow.destroy();
                    tahoe::forget_backdrop(hwnd);
                } else if let Some(rt) = view
                    .target
                    .and_then(|target| target.cast::<ID2D1RenderTarget>().ok())
                {
                    vidro::release_target(&rt);
                }
            }
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut paint);
            HISTORY.with(|state| {
                if let Some(view) = state.borrow_mut().as_mut() {
                    view.draw();
                }
            });
            let _ = EndPaint(hwnd, &paint);
        }
        WM_DPICHANGED => {
            let rect = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        WM_ACTIVATE => {
            if wparam.0 & 0xFFFF != WA_INACTIVE as usize {
                HISTORY.with(|state| {
                    if let Some(view) = state
                        .borrow_mut()
                        .as_mut()
                        .filter(|view| view.list.is_none())
                    {
                        view.refresh_requested = true;
                    }
                });
            }
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        WM_TIMER | WM_SIZE | WM_MOUSEWHEEL | WM_MOUSEHWHEEL | WM_VSCROLL | WM_KEYDOWN
        | WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
            let open = HISTORY.with(|state| {
                let mut state = state.borrow_mut();
                let view = state.as_mut()?;
                match message {
                    WM_TIMER => view.tick(),
                    WM_SIZE => {
                        capture_chrome::place(hwnd, view.layout().0);
                        view.set_scroll(view.scroll);
                    }
                    WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                        if message == WM_MOUSEHWHEEL && view.mode != View::Strip {
                            return None;
                        }
                        let delta = (wparam.0 >> 16) as i16 as i32;
                        view.wheel += if message == WM_MOUSEHWHEEL {
                            -delta
                        } else {
                            delta
                        };
                        let steps = view.wheel / 120;
                        view.wheel %= 120;
                        if steps != 0 {
                            if view.mode == View::Strip {
                                let index = view.selected.unwrap_or(0);
                                view.select(index.saturating_add_signed(-(steps as isize)));
                            } else {
                                view.set_scroll(
                                    view.scroll - steps * (view.row_height() as i32 / 2),
                                );
                            }
                        }
                    }
                    WM_VSCROLL => {
                        let (_, _, height, _, _) = view.layout();
                        let page = (height - HEADER) as i32;
                        let new_pos = match SCROLLBAR_COMMAND((wparam.0 & 0xFFFF) as i32) {
                            SB_LINEUP => view.scroll - view.row_height() as i32 / 3,
                            SB_LINEDOWN => view.scroll + view.row_height() as i32 / 3,
                            SB_PAGEUP => view.scroll - page,
                            SB_PAGEDOWN => view.scroll + page,
                            SB_TOP => 0,
                            SB_BOTTOM => i32::MAX,
                            SB_THUMBTRACK | SB_THUMBPOSITION => {
                                let mut info = SCROLLINFO {
                                    cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
                                    fMask: SIF_TRACKPOS,
                                    ..Default::default()
                                };
                                let _ = GetScrollInfo(hwnd, SB_VERT, &mut info);
                                info.nTrackPos
                            }
                            _ => view.scroll,
                        };
                        view.set_scroll(new_pos);
                    }
                    WM_KEYDOWN => {
                        let (_, _, _, cols, _) = view.layout();
                        let index = view.selected.unwrap_or(0);
                        match VIRTUAL_KEY(wparam.0 as u16) {
                            VK_ESCAPE => return Some((PathBuf::new(), false)),
                            VK_RETURN => {
                                return view.selected.and_then(|selected| view.open(selected))
                            }
                            VK_HOME => view.select(0),
                            VK_END => view.select(view.entries.len().saturating_sub(1)),
                            VK_LEFT if view.mode == View::Strip => view.select(index + 1),
                            VK_RIGHT if view.mode == View::Strip => {
                                view.select(index.saturating_sub(1))
                            }
                            VK_LEFT => view.select(index.saturating_sub(1)),
                            VK_RIGHT | VK_TAB => view.select(if view.selected.is_some() {
                                index + 1
                            } else {
                                0
                            }),
                            VK_UP | VK_PRIOR => view.select(index.saturating_sub(cols)),
                            VK_DOWN | VK_NEXT => view.select(if view.selected.is_some() {
                                index + cols
                            } else {
                                0
                            }),
                            _ => {}
                        }
                    }
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        let point = (get_x_lparam(lparam), get_y_lparam(lparam));
                        if message == WM_LBUTTONDBLCLK {
                            // Selecting a thumbnail can move it and its neighbors in the strip.
                            let index = if view.mode == View::Strip {
                                view.clicked.take()
                            } else {
                                view.hit(point.0, point.1)
                            };
                            return index.and_then(|index| view.open(index));
                        }
                        view.clicked = view.hit(point.0, point.1);
                        if message == WM_LBUTTONUP && view.mode == View::Strip {
                            let (scale, width, height, _, _) = view.layout();
                            let x = point.0 as f32 / scale;
                            let y = point.1 as f32 / scale;
                            let [older, newer] = view.strip_navigation(width, height);
                            let index = view.selected.unwrap_or(0);
                            if contains(older, x, y) {
                                view.select(index + 1);
                            } else if contains(newer, x, y) {
                                view.select(index.saturating_sub(1));
                            }
                        }
                        if let Some(index) = view.clicked {
                            if quick_panel {
                                return view.open(index);
                            }
                            view.select(index);
                        }
                    }
                    _ => {}
                }
                None
            });
            if let Some((path, video)) = open {
                close();
                if let Some(path) = path.to_str().filter(|path| !path.is_empty()) {
                    if quick_panel {
                        shell_open(path, None);
                    } else {
                        open_preview(path, video);
                    }
                }
            }
        }
        _ => return DefWindowProcW(hwnd, message, wparam, lparam),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_popup_anchors_below_the_camera_and_stays_on_its_monitor() {
        let work = RECT {
            left: -1920,
            top: 24,
            right: 0,
            bottom: 1080,
        };
        let anchor = POINT { x: -1100, y: 28 };
        let rect = quick_rect(work, 1.0, anchor);
        assert_eq!((rect.left + rect.right) / 2, anchor.x);
        assert_eq!(rect.top, 32);
        let edge = quick_rect(work, 1.5, POINT { x: -28, y: 28 });
        assert_eq!(edge.right, -12);
        assert!(edge.left > work.left && edge.bottom <= work.bottom);
    }

    #[test]
    fn period_and_application_filters_handle_new_and_untagged_captures() {
        let date = (2026, 12, 10);
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(31 * 86400);
        let mut entry = Capture {
            path: PathBuf::from("Screenshot.png"),
            video: false,
            modified: now,
            timestamp: String::new(),
            local_day: date,
            application: None,
            duration: None,
            thumb: ThumbState::New,
        };
        let app = Application::Named("Firefox".to_owned());
        assert!(Application::Unknown.includes(&entry));
        assert!(!app.includes(&entry));
        let indexed =
            application_index("C:\\Captures\\Screen.png\tFirefox\nC:\\Captures\\Old.png\t\n");
        entry.application = indexed
            .get("c:\\captures\\screen.png")
            .map(|name| (*name).to_owned());
        assert!(app.includes(&entry));
        assert!(Period::Today.includes(&entry, now, date));
        entry.modified -= Duration::from_secs(8 * 86400);
        assert!(!Period::Week.includes(&entry, now, date));
        assert!(Period::Month.includes(&entry, now, date));
    }

    #[test]
    fn strip_focuses_the_selection_and_keeps_captures_in_newest_to_oldest_order() {
        let cells = strip_cells(920.0, 320.0, STRIP_HEADER, 100, 50.0).collect::<Vec<_>>();
        let (position, (_, selected)) = cells
            .iter()
            .enumerate()
            .find(|(_, (index, _))| *index == 50)
            .unwrap();
        assert_eq!((selected.left + selected.right) / 2.0, 460.0);
        assert!(cells[position - 1].1.left > selected.right);
        assert!(cells[position + 1].1.right < selected.left);
        let (_, newest) = strip_cells(920.0, 320.0, STRIP_HEADER, 100, 0.0)
            .next()
            .unwrap();
        assert!((newest.right - (920.0 - PAD)).abs() < 0.01);
    }

    #[test]
    fn history_scans_dedicated_folders_for_renamed_captures() {
        let unique = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("wacos-history-test-{unique}"));
        let screenshots = root.join("Screenshots");
        let recordings = root.join("Captures");
        let documents = root.join("Documents");
        let png = screenshots.join("Renamed screenshot.PNG");
        let video = recordings.join("Renamed video.MP4");
        let legacy = documents.join("Capture d’écran 2026-12-03 à 14.15.16.png");
        let fixtures = [
            png.clone(),
            video.clone(),
            legacy.clone(),
            screenshots.join("Other type.mp4"),
            recordings.join("Other type.png"),
            documents.join("Renamed screenshot.PNG"),
            documents.join("Renamed video.MP4"),
            documents.join("Personal photo.png"),
        ];
        fs::create_dir(&root).unwrap();
        for folder in [&screenshots, &recordings, &documents] {
            fs::create_dir(folder).unwrap();
        }
        for fixture in &fixtures {
            fs::write(fixture, b"non-empty fixture").unwrap();
        }
        let entries = collect_from(
            None,
            vec![
                (screenshots.clone(), false, true),
                (recordings.clone(), true, true),
                (documents.clone(), false, false),
                (documents.clone(), true, false),
            ],
        );
        for fixture in &fixtures {
            fs::remove_file(fixture).unwrap();
        }
        for folder in [&screenshots, &recordings, &documents, &root] {
            fs::remove_dir(folder).unwrap();
        }
        let actual: BTreeMap<_, _> = entries
            .into_iter()
            .map(|entry| (entry.path, entry.video))
            .collect();
        assert_eq!(
            actual,
            BTreeMap::from([(png, false), (video, true), (legacy, false)])
        );
    }

    #[test]
    fn history_recognizes_capture_names_without_matching_unrelated_media() {
        for name in [
            "Screenshot 2026-12-03 14.15.16.png",
            "Screenshot 2026-12-03 at 14.15.16 (1) 3.PNG",
            "Captura de Tela 2026-12-03 às 14.15.16.png",
            "Capture d’écran 2026-12-03 à 14.15.16.png",
            "Screenshot 2026-12-03 14.15.16.JPG",
        ] {
            assert!(capture_name(Path::new(name), false), "{name}");
        }
        assert!(capture_name(
            Path::new("Recording 2026-12-03 14.15.16 (1).mp4"),
            true
        ));
        for name in [
            "Screenshot reference.png",
            "Recording backup.mp4",
            "Vacation.png",
            "Vacation.jpg",
            "Screenshot 2026-12-03 14.15.16 copy.png",
            "Screenshot 2026-12-03 14.15.16.mp4",
        ] {
            assert!(!capture_name(Path::new(name), false), "{name}");
            assert!(!capture_name(Path::new(name), true), "{name}");
        }
    }

    #[test]
    fn history_accepts_named_studio_exports_only_when_explicitly_indexed() {
        let unique = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let folder = std::env::temp_dir().join(format!("wacos-studio-history-test-{unique}"));
        fs::create_dir(&folder).unwrap();
        let exported = [
            folder.join("Walkthrough.gif"),
            folder.join("Demonstration.mp4"),
        ];
        let unindexed = folder.join("Personal animation.gif");
        let index = folder.join("test-index.txt");
        for path in exported.iter().chain([&unindexed]) {
            fs::write(path, b"non-empty media fixture").unwrap();
        }
        fs::write(
            &index,
            format!("{}\n{}\n", exported[0].display(), exported[1].display()),
        )
        .unwrap();
        let entries = collect_from(Some(&index), vec![(folder.clone(), false, false)]);
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries
                .iter()
                .filter(|entry| Filter::Gifs.includes(entry, false))
                .count(),
            1
        );
        assert_eq!(
            entries
                .iter()
                .filter(|entry| Filter::Videos.includes(entry, false))
                .count(),
            1
        );
        assert!(entries.iter().all(
            |entry| !Filter::All.includes(entry, true) && Filter::Removed.includes(entry, true)
        ));
        for path in exported.iter().chain([&unindexed, &index]) {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(folder).unwrap();
    }
}

#[cfg(test)]
pub(super) fn show_fixture(dark: bool, path: PathBuf, scale: f32, anchor: Option<POINT>) -> HWND {
    show_with(dark, anchor, move || {
        collect_from(None, vec![(path.clone(), false, true), (path, true, true)])
    });
    HISTORY.with_borrow_mut(|state| {
        let view = state.as_mut().unwrap();
        view.fixture_scale = Some(scale);
        view.hwnd
    })
}
#[cfg(test)]
pub(super) fn fixture_selection() -> Option<usize> {
    HISTORY.with_borrow(|slot| slot.as_ref().and_then(|view| view.selected))
}
#[cfg(test)]
pub(super) fn fixture_show_thumbnail_actions() {
    HISTORY.with_borrow_mut(|slot| {
        let view = slot.as_mut().unwrap();
        let index = view.selected.unwrap();
        let (scale, width, height, _, _) = view.layout();
        let (_, frame) = view
            .cells(width, height)
            .find(|(row, _)| *row == index)
            .unwrap();
        let quick = view.quick.as_mut().unwrap();
        quick.hover = Some(index);
        quick.hot_action = Some(QuickAction::Copy);
        for (action, area) in quick_action_buttons(
            fitted_thumbnail(frame, &view.entries[index]),
            width,
            height - STRIP_FOOTER,
        ) {
            let x = ((area.left + area.right) * scale / 2.0) as i32;
            let y = ((area.top + area.bottom) * scale / 2.0) as i32;
            assert!(view.quick_action_at(x, y) == Some((index, action)));
        }
        unsafe {
            let _ = InvalidateRect(view.hwnd, None, false);
        }
    });
}
#[cfg(test)]
pub(super) fn fixture_ready() -> bool {
    HISTORY.with_borrow(|slot| {
        let view = slot.as_ref().unwrap();
        !view.entries.is_empty()
            && view
                .entries
                .iter()
                .all(|entry| matches!(entry.thumb, ThumbState::Ready(..)))
    })
}
