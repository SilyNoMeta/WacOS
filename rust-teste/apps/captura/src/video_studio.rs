use crate::{localized as t, video_export::{self, Aspect, CursorStyle, Format, Settings}};
use crate::recording::camera_recording::{self, Appearance, Corner};
use comum::app2d::pick_file;
use comum::windows::core::*;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use comum::windows::Win32::Media::MediaFoundation::*;
use comum::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use comum::windows::Win32::UI::Controls::*;
use comum::windows::Win32::UI::HiDpi::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::{from_w, hiword, loword, pc, wz};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc};

const CLASS: PCWSTR = w!("WacOSVideoStudio");
const VIDEO_CLASS: PCWSTR = w!("WacOSVideoStudioImage");
const MF_VERSION: u32 = 0x0002_0070;
const PLAY: u32 = 101;
const TIMELINE: u32 = 102;
const IN: u32 = 103;
const OUT: u32 = 104;
const START: u32 = 105;
const END: u32 = 106;
const FPS: u32 = 107;
const HEIGHT: u32 = 108;
const ASPECT: u32 = 109;
const BACKGROUND: u32 = 110;
const ZOOM: u32 = 111;
const FORMAT: u32 = 112;
const EXPORT: u32 = 113;
const STATUS: u32 = 114;
const TIMER: usize = 1;
const VIDEO: u32 = 115;
const TIME: u32 = 116;
const CURSOR: u32 = 117;
const PLAYER_HOST: u32 = 118;
const CAMERA_CORNER: u32 = 119;
const CAMERA_SIZE: u32 = 120;
const CAMERA_SHAPE: u32 = 121;
const MOTION: u32 = 122;
const SS_LEFTNOWORDWRAP: WINDOW_STYLE = WINDOW_STYLE(0x000c);
const TBM_GETPOS: u32 = WM_USER;

struct Job {
    messages: mpsc::Receiver<ExportStatus>,
    cancel: Arc<AtomicBool>,
}

enum ExportStatus {
    Progress(u8),
    Done(std::result::Result<PathBuf, String>),
}

struct Studio {
    hwnd: HWND,
    player: IMFPMediaPlayer,
    path: PathBuf,
    preview: mpsc::Sender<(f64, Settings)>,
    thumbnails: mpsc::Receiver<video_export::Poster>,
    poster: Option<video_export::Poster>,
    focus: (f64, f64),
    duration: f64,
    font: HFONT,
    background: HBRUSH,
    dark: bool,
    job: Option<Job>,
    close_after_export: bool,
}

thread_local! {
    static STUDIO: RefCell<Option<Studio>> = const { RefCell::new(None) };
}

pub(super) fn close() {
    let hwnd = STUDIO.with_borrow(|slot| {
        let studio = slot.as_ref()?;
        if let Some(job) = &studio.job { job.cancel.store(true, Ordering::Release); }
        Some(studio.hwnd)
    });
    if let Some(hwnd) = hwnd { unsafe { let _ = DestroyWindow(hwnd); } }
}

pub(super) fn handle_message(msg: &MSG) -> bool {
    let window = STUDIO.with_borrow(|slot| slot.as_ref().map(|studio| studio.hwnd));
    window.is_some_and(|window| unsafe { IsDialogMessageW(window, msg).as_bool() })
}

pub(super) fn show(path: &str) {
    if let Some((window, exporting, same)) = STUDIO.with_borrow(|slot| {
        slot.as_ref().map(|studio| (studio.hwnd, studio.job.is_some(), studio.path == Path::new(path)))
    }) {
        unsafe {
            if same || exporting {
                let _ = ShowWindow(window, SW_RESTORE);
                let _ = SetForegroundWindow(window);
                return;
            }
            let _ = DestroyWindow(window);
        }
    }
    if let Err(error) = unsafe { create(path, comum::app2d::dark()) } {
        crate::capture_error(&t("Não foi possível abrir o estúdio de vídeo.", "Couldn’t open Video Studio.", "Impossible d’ouvrir le studio vidéo."), &error.to_string());
    }
}

unsafe fn create(path: &str, dark: bool) -> Result<()> {
    let hi = GetModuleHandleW(None)?;
    let controls = INITCOMMONCONTROLSEX { dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_BAR_CLASSES };
    let _ = InitCommonControlsEx(&controls);
    let wc = WNDCLASSW {
        hInstance: hi.into(), lpszClassName: CLASS, lpfnWndProc: Some(wnd_proc),
        hCursor: LoadCursorW(None, IDC_ARROW)?, hbrBackground: GetSysColorBrush(COLOR_WINDOW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let wc_video = WNDCLASSW {
        hInstance: hi.into(), lpszClassName: VIDEO_CLASS, lpfnWndProc: Some(video_proc),
        hCursor: LoadCursorW(None, IDC_CROSS)?, ..Default::default()
    };
    RegisterClassW(&wc_video);
    let title = wz(&t("Estúdio de vídeo", "Video Studio", "Studio vidéo"));
    let mut point = POINT::default();
    let _ = GetCursorPos(&mut point);
    let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY);
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(monitor, &mut info);
    let work = info.rcWork;
    let (mut dpi_x, mut dpi_y) = (96, 96);
    let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    let px = |n: i32| n * dpi_x as i32 / 96;
    let width = px(1020).min(work.right - work.left);
    let height = px(700).min(work.bottom - work.top);
    let hwnd = CreateWindowExW(WS_EX_CONTROLPARENT, CLASS, pc(&title), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        work.left + (work.right - work.left - width) / 2, work.top + (work.bottom - work.top - height) / 2,
        width, height, None, None, hi, None)?;
    let enabled = BOOL::from(dark);
    let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(20), (&enabled as *const BOOL).cast(), 4);

    child(hwnd, VIDEO_CLASS, "", VIDEO, WINDOW_STYLE(0), false);
    let video = child(hwnd, w!("STATIC"), "", PLAYER_HOST, WINDOW_STYLE(0), false);
    let _ = ShowWindow(video, SW_HIDE);
    let mut player: Option<IMFPMediaPlayer> = None;
    if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
        let _ = DestroyWindow(hwnd);
        return Err(error);
    }
    if let Err(error) = MFPCreateMediaPlayer(pc(&wz(path)), false, MFP_CREATION_OPTIONS(0), None::<&IMFPMediaPlayerCallback>, video, Some(&mut player)) {
        let _ = DestroyWindow(hwnd);
        let _ = MFShutdown();
        return Err(error);
    }
    let Some(player) = player else {
        let _ = DestroyWindow(hwnd);
        let _ = MFShutdown();
        return Err(E_FAIL.into());
    };
    let font = CreateFontW(-px(14), 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET.0 as u32, 0, 0, CLEARTYPE_QUALITY.0 as u32, 0, w!("Segoe UI"));
    let background = CreateSolidBrush(if dark { COLORREF(0x00232325) } else { COLORREF(0x00f6f5f4) });
    let (preview, requests) = mpsc::channel();
    let (frames, thumbnails) = mpsc::channel();
    let movie = PathBuf::from(path);
    let has_cursor_track = crate::pointer_trace::path(&movie).is_file();
    let has_camera = camera_recording::path(&movie).is_file();
    let preview_path = movie.clone();
    std::thread::spawn(move || { let _ = video_export::preview_frames(&preview_path, requests, frames); });
    STUDIO.set(Some(Studio { hwnd, player, path: movie, preview, thumbnails, poster: None, focus: (0.5, 0.5), duration: 0.0, font, background, dark, job: None, close_after_export: false }));
    let name = Path::new(path).file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    for (id, caption) in [
        (201, name.into_owned()),
        (202, t("Recorte", "Trim", "Découpage")),
        (203, t("Início (s)", "Start (s)", "Début (s)")),
        (204, t("Fim (s)", "End (s)", "Fin (s)")),
        (205, t("Formato", "Format", "Format")),
        (206, t("Quadros/s", "Frames/sec", "Images/s")),
        (207, t("Altura máxima", "Max. height", "Hauteur max.")),
        (208, t("Proporção", "Aspect ratio", "Proportions")),
        (209, t("Fundo e margem", "Background and padding", "Fond et marge")),
        (210, t("Zoom", "Zoom", "Zoom")),
        (211, t("Cursor", "Pointer", "Pointeur")),
        (212, t("Posição da câmera", "Camera position", "Position caméra")),
        (213, t("Tamanho", "Size", "Taille")),
        (214, t("Forma", "Shape", "Forme")),
        (215, t("Desfoque", "Motion blur", "Flou de mouvement")),
        (STATUS, t("Carregando vídeo…", "Loading video…", "Chargement de la vidéo…")),
        (TIME, String::new()),
    ] {
        let label = child(hwnd, w!("STATIC"), &caption, id, SS_LEFTNOWORDWRAP, false);
        if matches!(id, 212..=214) && !has_camera { let _ = ShowWindow(label, SW_HIDE); }
    }
    for (id, caption) in [
        (PLAY, t("Reproduzir", "Play", "Lire")),
        (IN, t("Marcar início", "Set start", "Définir le début")),
        (OUT, t("Marcar fim", "Set end", "Définir la fin")),
        (EXPORT, t("Exportar…", "Export…", "Exporter…")),
    ] {
        child(hwnd, w!("BUTTON"), &caption, id, WINDOW_STYLE(BS_OWNERDRAW as u32), true);
    }
    for (id, value) in [(START, seconds_label(0.0)), (END, String::new())] {
        child(hwnd, w!("EDIT"), &value, id, WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), true);
    }
    let track = child(hwnd, TRACKBAR_CLASSW, "", TIMELINE, WINDOW_STYLE(TBS_NOTICKS | TBS_ENABLESELRANGE), true);
    SendMessageW(track, TBM_SETRANGEMAX, WPARAM(1), LPARAM(1000));
    for (id, choices, default) in [
        (FORMAT, vec!["MP4".into(), "GIF".into()], 0),
        (FPS, ["10", "15", "24", "30", "60"].into_iter().map(str::to_string).collect(), 3),
        (HEIGHT, ["480p", "720p", "1080p", "2160p"].into_iter().map(str::to_string).collect(), 2),
        (ASPECT, vec![t("Original", "Original", "Original"), "16:9".into(), "1:1".into(), "9:16".into()], 0),
        (BACKGROUND, vec![t("Preto · sem margem", "Black · no padding", "Noir · sans marge"), t("Grafite", "Graphite", "Graphite"), t("Azul", "Blue", "Bleu"), t("Claro", "Light", "Clair")], 0),
        (ZOOM, vec!["100%".into(), "125%".into(), "150%".into(), "200%".into(), t("Automático pelos cliques", "Automatically follow clicks", "Automatique sur les clics")], 0),
        (CURSOR, vec![t("Oculto", "Hidden", "Masqué"), t("Cursor", "Pointer", "Pointeur"), t("Cursor e cliques", "Pointer and clicks", "Pointeur et clics")], 0),
        (MOTION, vec![t("Desligado", "Off", "Désactivé"), t("Leve", "Subtle", "Léger"), t("Forte", "Strong", "Marqué")], 0),
        (CAMERA_CORNER, vec![
            t("Oculta", "Hidden", "Masquée"), t("Superior esquerda", "Top left", "Haut gauche"),
            t("Superior direita", "Top right", "Haut droit"), t("Inferior esquerda", "Bottom left", "Bas gauche"),
            t("Inferior direita", "Bottom right", "Bas droit"),
        ], if has_camera { 4 } else { 0 }),
        (CAMERA_SIZE, vec![t("Pequena", "Small", "Petite"), t("Média", "Medium", "Moyenne"), t("Grande", "Large", "Grande")], 1),
        (CAMERA_SHAPE, vec![t("Círculo", "Circle", "Cercle"), t("Retângulo", "Rectangle", "Rectangle")], 0),
    ] {
        let style = WINDOW_STYLE((CBS_DROPDOWNLIST | CBS_HASSTRINGS | CBS_OWNERDRAWFIXED) as u32) | WS_VSCROLL;
        let combo = child(hwnd, w!("COMBOBOX"), "", id, style, true);
        SendMessageW(combo, CB_SETITEMHEIGHT, WPARAM(usize::MAX), LPARAM(px(23) as isize));
        for choice in choices.into_iter().take(if id == ZOOM && !has_cursor_track { 4 } else { usize::MAX }) {
            SendMessageW(combo, CB_ADDSTRING, WPARAM(0), LPARAM(wz(&choice).as_ptr() as isize));
        }
        SendMessageW(combo, CB_SETCURSEL, WPARAM(default), LPARAM(0));
        if id == CURSOR && !has_cursor_track {
            let _ = comum::windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(combo, false);
        }
        if matches!(id, CAMERA_CORNER | CAMERA_SIZE | CAMERA_SHAPE) && !has_camera {
            let _ = ShowWindow(combo, SW_HIDE);
        }
    }
    let _ = SetTimer(hwnd, TIMER, 34, None);
    layout(hwnd);
    request_preview(hwnd, 0.0);
    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    let _ = SetForegroundWindow(hwnd);
    Ok(())
}

unsafe fn child(parent: HWND, class: PCWSTR, name: &str, id: u32, style: WINDOW_STYLE, tab: bool) -> HWND {
    let hi = GetModuleHandleW(None).unwrap_or_default();
    let tab = if tab { WS_TABSTOP } else { WINDOW_STYLE(0) };
    let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), class, pc(&wz(name)), WS_CHILD | WS_VISIBLE | style | tab,
        0, 0, 0, 0, parent, HMENU(id as usize as *mut _), hi, None).unwrap_or_default();
    if let Some((font, dark)) = STUDIO.with_borrow(|studio| studio.as_ref().map(|studio| (studio.font, studio.dark))) {
        SendMessageW(hwnd, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(0));
        if dark && tab != WINDOW_STYLE(0) {
            let _ = SetWindowTheme(hwnd, w!("DarkMode_Explorer"), PCWSTR::null());
        }
    }
    hwnd
}

fn control(hwnd: HWND, id: u32) -> HWND {
    unsafe { GetDlgItem(hwnd, id as i32).unwrap_or_default() }
}

unsafe fn layout(hwnd: HWND) {
    let dpi = GetDpiForWindow(hwnd).max(96) as i32;
    let px = |n: i32| n * dpi / 96;
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let left = px(18);
    let side = px(220);
    let right = rc.right - side - left;
    let canvas = (right - left * 2).max(100);
    let frame_bottom = (rc.bottom - px(142)).max(px(190));
    let put = |id, x, y, w, h| { let _ = MoveWindow(control(hwnd, id), x, y, w, h, true); };
    put(201, left, px(16), rc.right - left * 2, px(24));
    put(VIDEO, left, px(45), canvas, frame_bottom - px(45));
    put(PLAY, left, frame_bottom + px(12), px(94), px(32));
    put(TIMELINE, left + px(102), frame_bottom + px(12), (canvas - px(180)).max(px(20)), px(30));
    put(TIME, left + canvas - px(70), frame_bottom + px(16), px(70), px(24));
    put(202, left, frame_bottom + px(54), px(88), px(23));
    put(203, left, frame_bottom + px(81), px(68), px(23));
    put(START, left + px(70), frame_bottom + px(78), px(71), px(27));
    put(IN, left + px(148), frame_bottom + px(78), px(118), px(27));
    put(204, left + px(278), frame_bottom + px(81), px(57), px(23));
    put(END, left + px(336), frame_bottom + px(78), px(71), px(27));
    put(OUT, left + px(414), frame_bottom + px(78), px(118), px(27));
    let row_height = ((rc.bottom - px(155)) / 7).clamp(px(43), px(62));
    let gap = px(12);
    let half = (side - gap) / 2;
    for (row, entries) in [
        [(205, FORMAT), (206, FPS)], [(207, HEIGHT), (208, ASPECT)], [(209, BACKGROUND), (0, 0)],
        [(210, ZOOM), (0, 0)], [(211, CURSOR), (215, MOTION)], [(212, CAMERA_CORNER), (0, 0)],
        [(213, CAMERA_SIZE), (214, CAMERA_SHAPE)],
    ].into_iter().enumerate() {
        let y = px(46) + row as i32 * row_height;
        let paired = entries[1].0 != 0;
        for (i, (label, combo)) in entries.into_iter().enumerate().filter(|(_, (label, _))| *label != 0) {
            let x = right + (half + gap) * i as i32;
            let width = if paired { half } else { side };
            put(label, x, y, width, px(22));
            put(combo, x, y + px(23), width, px(180));
        }
    }
    put(EXPORT, right, rc.bottom - px(106), side, px(36));
    put(STATUS, left, rc.bottom - px(28), rc.right - 2 * left, px(26));
}

fn player() -> Option<IMFPMediaPlayer> {
    STUDIO.with_borrow(|studio| studio.as_ref().map(|studio| studio.player.clone()))
}

fn set_text(hwnd: HWND, text: &str) {
    unsafe { let _ = SetWindowTextW(hwnd, pc(&wz(text))); }
}

fn read_seconds(hwnd: HWND, id: u32) -> Option<f64> {
    let mut buffer = [0; 32];
    let count = unsafe { GetWindowTextW(control(hwnd, id), &mut buffer) };
    from_w(&buffer[..count as usize]).trim().replace(',', ".").parse::<f64>().ok().filter(|n| n.is_finite())
}

fn seconds_label(seconds: f64) -> String {
    let number = format!("{seconds:.2}");
    if matches!(comum::idioma::current(), comum::idioma::FR | comum::idioma::PT) { number.replace('.', ",") } else { number }
}

fn position(player: &IMFPMediaPlayer) -> f64 {
    unsafe { player.GetPosition(&GUID::zeroed()).ok().and_then(|v| i64::try_from(&v).ok()).unwrap_or(0) as f64 / 1e7 }
}

fn seek(player: &IMFPMediaPlayer, at: f64) {
    unsafe { let _ = player.SetPosition(&GUID::zeroed(), &PROPVARIANT::from((at * 1e7) as i64)); }
}

fn combo(hwnd: HWND, id: u32) -> usize {
    unsafe { SendMessageW(control(hwnd, id), CB_GETCURSEL, WPARAM(0), LPARAM(0)).0.max(0) as usize }
}

fn settings(hwnd: HWND, start: f64, end: f64) -> Settings {
    let bg = combo(hwnd, BACKGROUND);
    let zoom = combo(hwnd, ZOOM);
    let camera = [
        None, Some(Corner::TopLeft), Some(Corner::TopRight), Some(Corner::BottomLeft), Some(Corner::BottomRight),
    ][combo(hwnd, CAMERA_CORNER)].map(|corner| Appearance {
        corner, size: [0.15, 0.22, 0.30][combo(hwnd, CAMERA_SIZE)], round: combo(hwnd, CAMERA_SHAPE) == 0,
    });
    Settings {
        start, end,
        format: if combo(hwnd, FORMAT) == 1 { Format::Gif } else { Format::Mp4 },
        fps: [10, 15, 24, 30, 60][combo(hwnd, FPS)],
        max_height: [480, 720, 1080, 2160][combo(hwnd, HEIGHT)],
        aspect: [Aspect::Source, Aspect::Wide, Aspect::Square, Aspect::Portrait][combo(hwnd, ASPECT)],
        background: [[0, 0, 0], [46, 39, 36], [125, 64, 30], [244, 241, 238]][bg],
        padding: if bg == 0 { 0.0 } else { 0.12 },
        zoom: [1.0, 1.25, 1.5, 2.0, 1.65][zoom],
        automatic_zoom: zoom == 4,
        cursor: [CursorStyle::Hidden, CursorStyle::Arrow, CursorStyle::Highlights][combo(hwnd, CURSOR)],
        camera,
        motion: [0, 18, 35][combo(hwnd, MOTION)],
        focus: STUDIO.with_borrow(|slot| slot.as_ref().map(|studio| studio.focus).unwrap_or((0.5, 0.5))),
    }
}

fn request_preview(window: HWND, at: f64) {
    let settings = settings(window, 0.0, 0.0);
    STUDIO.with_borrow(|slot| {
        if let Some(studio) = slot.as_ref() { let _ = studio.preview.send((at, settings)); }
    });
}

fn export(hwnd: HWND) {
    let Some((source, duration, busy)) = STUDIO.with_borrow(|slot| slot.as_ref().map(|s| (s.path.clone(), s.duration, s.job.is_some()))) else { return };
    if busy {
        STUDIO.with_borrow(|slot| { if let Some(job) = slot.as_ref().and_then(|s| s.job.as_ref()) { job.cancel.store(true, Ordering::Release); } });
        return;
    }
    let start = read_seconds(hwnd, START).unwrap_or(-1.0);
    let end = read_seconds(hwnd, END).unwrap_or(0.0);
    if start < 0.0 || end <= start || end > duration + 0.02 {
        set_text(control(hwnd, STATUS), &t("Escolha um início e um fim válidos.", "Choose valid start and end times.", "Choisissez un début et une fin valides."));
        return;
    }
    let settings = settings(hwnd, start, end);
    let format = settings.format;
    let ext = format.extension();
    let original = source.file_stem().and_then(|s| s.to_str()).unwrap_or("Video");
    let pattern = format!("*.{ext}");
    let basename = format!("{original} - {}", t("editado", "edited", "montage"));
    let Some(path) = pick_file(true, &[(if format == Format::Gif { "GIF" } else { "MP4" }, &pattern)], Some(ext), Some(&basename)) else { return };
    let output = PathBuf::from(path);
    if !output.extension().is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case(ext)) {
        set_text(control(hwnd, STATUS), &t("A extensão precisa corresponder ao formato.", "Use the extension for the selected format.", "L’extension doit correspondre au format choisi."));
        return;
    }
    if video_export::same_file(&source, &output) {
        set_text(control(hwnd, STATUS), &t("Escolha um arquivo diferente da gravação original.", "Choose a file other than the original recording.", "Choisissez un fichier différent de l’enregistrement original."));
        return;
    }
    if let Some(player) = player() { unsafe { let _ = player.Pause(); } }
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let (tx, messages) = mpsc::channel();
    std::thread::spawn(move || {
        let mut last = None;
        let result = video_export::save(&source, &output, settings, &worker_cancel, |percent| {
            // Progress is naturally bounded to one message per percentage point.
            if last != Some(percent) {
                let _ = tx.send(ExportStatus::Progress(percent));
                last = Some(percent);
            }
        });
        let _ = tx.send(ExportStatus::Done(result.map(|()| output).map_err(|error| error.to_string())));
    });
    STUDIO.with_borrow_mut(|slot| {
        if let Some(studio) = slot.as_mut() { studio.job = Some(Job { messages, cancel }); }
    });
    set_text(control(hwnd, EXPORT), &t("Cancelar exportação", "Cancel export", "Annuler l’export"));
    set_text(control(hwnd, STATUS), &t("Exportando…", "Exporting…", "Export en cours…"));
}

fn tick(hwnd: HWND) {
    let Some(player) = player() else { return };
    let refresh = STUDIO.with_borrow_mut(|slot| {
        let Some(studio) = slot.as_mut() else { return false };
        let Some(frame) = studio.thumbnails.try_iter().last() else { return false };
        studio.poster = Some(frame);
        true
    });
    if refresh { unsafe { let _ = InvalidateRect(control(hwnd, VIDEO), None, false); } }
    let (duration, ready) = STUDIO.with_borrow_mut(|slot| {
        let Some(studio) = slot.as_mut() else { return (0.0, false) };
        if studio.duration > 0.0 { return (studio.duration, false); }
        studio.duration = unsafe { player.GetDuration(&GUID::zeroed()).ok().and_then(|v| u64::try_from(&v).ok()).unwrap_or(0) as f64 / 1e7 };
        (studio.duration, studio.duration > 0.0)
    });
    if ready {
        set_text(control(hwnd, STATUS), "");
        set_text(control(hwnd, END), &seconds_label(duration));
    }
    if duration > 0.0 {
        let at = position(&player);
        let playing = unsafe { player.GetState().is_ok_and(|s| s == MFP_MEDIAPLAYER_STATE_PLAYING) };
        if playing { request_preview(hwnd, at); }
        if playing && read_seconds(hwnd, END).is_some_and(|end| at >= end) {
            unsafe { let _ = player.Pause(); }
            request_preview(hwnd, at);
        }
        let slider = control(hwnd, TIMELINE);
        let position = |seconds: f64| (seconds / duration * 1000.0).clamp(0.0, 1000.0) as isize;
        if let (Some(start), Some(end)) = (read_seconds(hwnd, START), read_seconds(hwnd, END)) {
            if start <= end {
                unsafe { SendMessageW(slider, TBM_SETSEL, WPARAM(1), LPARAM(position(start) | (position(end) << 16))); }
            }
        }
        unsafe { SendMessageW(slider, TBM_SETPOS, WPARAM(1), LPARAM(position(at))); }
        set_text(control(hwnd, TIME), &format!("{} s", seconds_label(at)));
        let label = if playing { t("Pausar", "Pause", "Pause") } else { t("Reproduzir", "Play", "Lire") };
        let mut current = [0; 30];
        let button = control(hwnd, PLAY);
        let count = unsafe { GetWindowTextW(button, &mut current) } as usize;
        if from_w(&current[..count]) != label { set_text(button, &label); }
    }
    let messages = STUDIO.with_borrow(|slot| {
        slot.as_ref().and_then(|studio| studio.job.as_ref()).map(|job| job.messages.try_iter().collect::<Vec<_>>()).unwrap_or_default()
    });
    for message in messages {
        match message {
            ExportStatus::Progress(percent) => set_text(control(hwnd, STATUS), &format!("{} {percent}%", t("Exportando…", "Exporting…", "Export en cours…"))),
            ExportStatus::Done(result) => {
                let (close, cancelled) = STUDIO.with_borrow_mut(|slot| {
                    if let Some(studio) = slot.as_mut() {
                        let cancelled = studio.job.take().is_some_and(|job| job.cancel.load(Ordering::Acquire));
                        (studio.close_after_export, cancelled)
                    } else { (false, false) }
                });
                if close {
                    unsafe { let _ = DestroyWindow(hwnd); }
                    return;
                }
                set_text(control(hwnd, EXPORT), &t("Exportar…", "Export…", "Exporter…"));
                let status = match result {
                    Ok(path) => {
                        crate::history::remember(&path);
                        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
                        format!("{} {name}", t("Arquivo salvo:", "Saved:", "Fichier enregistré :"))
                    }
                    Err(_) if cancelled => t("Exportação cancelada.", "Export cancelled.", "Export annulé."),
                    Err(error) => format!("{} {error}", t("Falha na exportação.", "Export failed.", "Échec de l’export.")),
                };
                set_text(control(hwnd, STATUS), &status);
            }
        }
    }
}

fn fit_rect(bounds: RECT, width: usize, height: usize) -> RECT {
    let scale = (f64::from(bounds.right) / width as f64).min(f64::from(bounds.bottom) / height as f64);
    let (w, h) = ((width as f64 * scale) as i32, (height as f64 * scale) as i32);
    let (x, y) = ((bounds.right - w) / 2, (bounds.bottom - h) / 2);
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

unsafe extern "system" fn video_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONUP => {
            if let Some(player) = player() {
                let _ = player.Pause();
                let mut bounds = RECT::default();
                let _ = GetClientRect(hwnd, &mut bounds);
                STUDIO.with_borrow_mut(|slot| {
                    if let Some(studio) = slot.as_mut() {
                        if let Some(poster) = &studio.poster {
                            let rect = fit_rect(bounds, poster.width, poster.height);
                            let (x, y) = (comum::get_x_lparam(lparam), comum::get_y_lparam(lparam));
                            studio.focus = (
                                (f64::from(x - rect.left) / f64::from((rect.right - rect.left).max(1))).clamp(0.0, 1.0),
                                (f64::from(y - rect.top) / f64::from((rect.bottom - rect.top).max(1))).clamp(0.0, 1.0),
                            );
                        }
                    }
                });
                if let Ok(parent) = GetParent(hwnd) { request_preview(parent, position(&player)); }
            }
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut paint);
            {
                let mut bounds = RECT::default();
                let _ = GetClientRect(hwnd, &mut bounds);
                let _ = FillRect(dc, &bounds, HBRUSH(GetStockObject(BLACK_BRUSH).0));
                STUDIO.with_borrow(|slot| {
                    if let Some(poster) = slot.as_ref().and_then(|studio| studio.poster.as_ref()) {
                        let r = fit_rect(bounds, poster.width, poster.height);
                        let bmp = BITMAPINFO {
                            bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: poster.width as i32, biHeight: poster.height as i32, biPlanes: 1, biBitCount: 32, ..Default::default() },
                            ..Default::default()
                        };
                        SetStretchBltMode(dc, HALFTONE);
                        StretchDIBits(dc, r.left, r.top, r.right - r.left, r.bottom - r.top, 0, 0, poster.width as i32, poster.height as i32, Some(poster.pixels.as_ptr().cast()), &bmp, DIB_RGB_COLORS, SRCCOPY);
                    }
                });
            }
            let _ = EndPaint(hwnd, &paint);
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    LRESULT(0)
}

unsafe fn paint_combo(item: &DRAWITEMSTRUCT) {
    let dark = STUDIO.with_borrow(|slot| slot.as_ref().is_some_and(|studio| studio.dark));
    let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
    let disabled = item.itemState.0 & ODS_DISABLED.0 != 0;
    let fill = if selected { COLORREF(0x00c85414) } else if dark { COLORREF(0x00343437) } else { COLORREF(0x00fcfbfa) };
    let brush = CreateSolidBrush(fill);
    FillRect(item.hDC, &item.rcItem, brush);
    let _ = DeleteObject(brush);
    if item.itemID == u32::MAX { return; }
    let len = SendMessageW(item.hwndItem, CB_GETLBTEXTLEN, WPARAM(item.itemID as usize), LPARAM(0)).0;
    if len <= 0 { return; }
    let mut buffer = vec![0; len as usize + 1];
    SendMessageW(item.hwndItem, CB_GETLBTEXT, WPARAM(item.itemID as usize), LPARAM(buffer.as_mut_ptr() as isize));
    SetBkMode(item.hDC, TRANSPARENT);
    SetTextColor(item.hDC, if disabled { COLORREF(0x008e8c89) } else if selected || dark { COLORREF(0x00f9f8f7) } else { COLORREF(0x00232121) });
    let mut text = item.rcItem;
    text.left += 4;
    DrawTextW(item.hDC, &mut buffer[..len as usize], &mut text, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
    if item.itemState.0 & ODS_FOCUS.0 != 0 { let _ = DrawFocusRect(item.hDC, &item.rcItem); }
}

unsafe fn paint_button(item: &DRAWITEMSTRUCT) {
    let Some((dark, background)) = STUDIO.with_borrow(|slot| slot.as_ref().map(|studio| (studio.dark, studio.background))) else { return };
    let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
    let primary = item.CtlID == EXPORT;
    let fill = match (primary, dark, pressed) {
        (true, _, false) => COLORREF(0x00c85414),
        (true, _, true) => COLORREF(0x0099390b),
        (false, true, false) => COLORREF(0x00343437),
        (false, true, true) => COLORREF(0x0048484d),
        (false, false, false) => COLORREF(0x00eae9e7),
        (false, false, true) => COLORREF(0x00d6d5d4),
    };
    let dc = item.hDC;
    let r = item.rcItem;
    FillRect(dc, &r, background);
    let radius = (r.bottom - r.top) / 3;
    let brush = CreateSolidBrush(fill);
    let old_brush = SelectObject(dc, brush);
    let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
    let _ = RoundRect(dc, r.left, r.top, r.right, r.bottom, radius, radius);
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    let _ = DeleteObject(brush);
    let mut buffer = [0; 96];
    let len = GetWindowTextW(item.hwndItem, &mut buffer) as usize;
    let mut text_rect = r;
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, if primary || dark { COLORREF(0x00ffffff) } else { COLORREF(0x00232121) });
    DrawTextW(dc, &mut buffer[..len], &mut text_rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
    if item.itemState.0 & ODS_FOCUS.0 != 0 {
        let rect = RECT { left: r.left + 4, top: r.top + 4, right: r.right - 4, bottom: r.bottom - 4 };
        let _ = DrawFocusRect(dc, &rect);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => layout(hwnd),
        WM_MEASUREITEM => {
            if let Some(item) = (lparam.0 as *mut MEASUREITEMSTRUCT).as_mut() {
                if item.CtlType == ODT_COMBOBOX {
                    item.itemHeight = (23 * GetDpiForWindow(hwnd).max(96) / 96).max(20);
                    return LRESULT(1);
                }
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        WM_DRAWITEM => {
            if let Some(item) = (lparam.0 as *const DRAWITEMSTRUCT).as_ref() {
                if item.CtlType == ODT_COMBOBOX {
                    paint_combo(item);
                    return LRESULT(1);
                }
                if matches!(item.CtlID, PLAY | IN | OUT | EXPORT) {
                    paint_button(item);
                    return LRESULT(1);
                }
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        WM_ERASEBKGND => {
            if let Some(brush) = STUDIO.with_borrow(|slot| slot.as_ref().map(|studio| studio.background)) {
                let mut rect = RECT::default();
                let _ = GetClientRect(hwnd, &mut rect);
                FillRect(HDC(wparam.0 as *mut _), &rect, brush);
                return LRESULT(1);
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let colors = STUDIO.with_borrow(|slot| slot.as_ref().map(|studio| (studio.dark, studio.background)));
            if let Some((dark, brush)) = colors {
                let hdc = HDC(wparam.0 as *mut _);
                let background = if dark { COLORREF(0x00232325) } else { COLORREF(0x00f6f5f4) };
                SetTextColor(hdc, if dark { COLORREF(0x00f4f3f2) } else { COLORREF(0x00232121) });
                SetBkColor(hdc, background);
                return LRESULT(brush.0 as isize);
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        WM_TIMER if wparam.0 == TIMER => tick(hwnd),
        WM_DPICHANGED => {
            let suggested = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, suggested.left, suggested.top, suggested.right - suggested.left, suggested.bottom - suggested.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        WM_GETMINMAXINFO => {
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            let info = &mut *(lparam.0 as *mut MINMAXINFO);
            info.ptMinTrackSize = POINT { x: 810 * dpi / 96, y: 545 * dpi / 96 };
        }
        WM_HSCROLL if HWND(lparam.0 as *mut _) == control(hwnd, TIMELINE) => {
            if let Some(player) = player() {
                let duration = STUDIO.with_borrow(|slot| slot.as_ref().map(|studio| studio.duration).unwrap_or(0.0));
                let position = SendMessageW(control(hwnd, TIMELINE), TBM_GETPOS, WPARAM(0), LPARAM(0)).0;
                let at = duration * position as f64 / 1000.0;
                let _ = player.Pause();
                seek(&player, at);
                request_preview(hwnd, at);
            }
        }
        WM_COMMAND if hiword(wparam.0) == CBN_SELCHANGE as u32 => {
            if let Some(player) = player() {
                let _ = player.Pause();
                request_preview(hwnd, position(&player));
            }
        }
        WM_COMMAND if hiword(wparam.0) == BN_CLICKED as u32 => {
            let id = loword(wparam.0);
            if id == EXPORT { export(hwnd); }
            if let Some(player) = player() {
                match id {
                    IN => set_text(control(hwnd, START), &seconds_label(position(&player))),
                    OUT => set_text(control(hwnd, END), &seconds_label(position(&player))),
                    PLAY => {
                        if player.GetState().is_ok_and(|s| s == MFP_MEDIAPLAYER_STATE_PLAYING) {
                            let _ = player.Pause();
                            request_preview(hwnd, position(&player));
                        } else {
                            let start = read_seconds(hwnd, START).unwrap_or(0.0);
                            let end = read_seconds(hwnd, END).unwrap_or(f64::MAX);
                            let at = position(&player);
                            if at < start || at >= end - 0.05 { seek(&player, start); }
                            let _ = player.Play();
                        }
                    }
                    _ => {}
                }
            }
        }
        WM_CLOSE => {
            let pending = STUDIO.with_borrow_mut(|slot| {
                let Some(studio) = slot.as_mut() else { return false };
                if let Some(job) = &studio.job {
                    studio.close_after_export = true;
                    job.cancel.store(true, Ordering::Release);
                    return true;
                }
                false
            });
            if !pending { let _ = DestroyWindow(hwnd); }
        }
        WM_DESTROY => {
            if let Some(studio) = STUDIO.take() {
                let _ = studio.player.Shutdown();
                let _ = DeleteObject(studio.font);
                let _ = DeleteObject(studio.background);
                let _ = MFShutdown();
            }
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    #[ignore = "opens only Studio with a synthetic video; optional WACOS_STUDIO_TEST_OUTPUT directory"]
    fn studio_shows_a_synthetic_clip_in_both_themes() {
        let directory = std::env::temp_dir().join(format!("wacos-studio-ui-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let source = directory.join("Essai de montage · mire synthétique.mp4");
        let worker_path = source.clone();
        std::thread::spawn(move || {
            use crate::recording::{Encoder, MediaFoundation};
            let _mf = MediaFoundation::start().unwrap();
            let (width, height) = (512, 288);
            let mut writer = Encoder::with_fps(&worker_path, width as i32, height as i32, false, 24).unwrap();
            let mut frame = vec![0; width * height * 4];
            for (y, row) in frame.chunks_exact_mut(width * 4).enumerate() {
                for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                    let color = match (x / 128, y / 96) {
                        (0, _) => [218, 159, 102, 255],
                        (1, 0) => [93, 204, 237, 255],
                        (2, 1) => [201, 140, 123, 255],
                        _ => [82, 50, 37, 255],
                    };
                    pixel.copy_from_slice(&color);
                }
            }
            for i in 0..24 { writer.write(&frame, i * 10_000_000 / 24).unwrap(); }
            writer.finish().unwrap();
        }).join().unwrap();
        assert!(comum::app2d::init());
        for dark in [false, true] {
            unsafe {
                create(&source.to_string_lossy(), dark).unwrap();
                let hwnd = STUDIO.with_borrow(|slot| slot.as_ref().unwrap().hwnd);
                let start = Instant::now();
                loop {
                    let mut msg = MSG::default();
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        if !handle_message(&msg) {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                    if start.elapsed() >= Duration::from_secs(2) { break; }
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(STUDIO.with_borrow(|slot| slot.as_ref().unwrap().duration) > 0.9);
                if let Some(output) = std::env::var_os("WACOS_STUDIO_TEST_OUTPUT") {
                    use comum::windows::Win32::Graphics::Imaging::*;
                    use comum::windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
                    let frame = crate::wgc_capture(hwnd, crate::efb_of(hwnd), None).expect("Studio test window");
                    let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None::<&IUnknown>, CLSCTX_INPROC_SERVER).unwrap();
                    let bitmap = wic.CreateBitmapFromMemory(frame.w as u32, frame.h as u32, &GUID_WICPixelFormat32bppBGRA, frame.w as u32 * 4, &frame.px).unwrap();
                    let path = PathBuf::from(output).join(if dark { "studio-sombre.png" } else { "studio-clair.png" });
                    comum::app2d::salvar_png(&bitmap, &path.to_string_lossy()).unwrap();
                }
                let _ = DestroyWindow(hwnd);
            }
        }
        std::fs::remove_file(source).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
}
