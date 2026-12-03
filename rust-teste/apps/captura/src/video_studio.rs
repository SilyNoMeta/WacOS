mod filmstrip;

use crate::recording::camera_recording::{self, Appearance, Corner};
use crate::video_timeline::{Span, Timeline, TICKS};
use crate::{
    localized as t,
    video_export::{self, Aspect, CursorStyle, Format, Settings},
};
use comum::app2d::pick_file;
use comum::windows::core::*;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::Media::MediaFoundation::*;
use comum::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use comum::windows::Win32::UI::Controls::*;
use comum::windows::Win32::UI::HiDpi::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::{from_w, hiword, loword, pc, wz};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};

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
const CUT_START: u32 = 123;
const CUT_END: u32 = 124;
const CUT_ADD: u32 = 125;
const CUT_UNDO: u32 = 126;
const CUT_SUMMARY: u32 = 127;
const FILMSTRIP: u32 = 128;
const INSPECTOR: u32 = 129;
const VOLUME: u32 = 130;
const VOLUME_LABEL: u32 = 131;
const SS_LEFTNOWORDWRAP: WINDOW_STYLE = WINDOW_STYLE(0x000c);
const TBM_GETPOS: u32 = WM_USER;

struct Job {
    messages: mpsc::Receiver<ExportStatus>,
    cancel: Arc<AtomicBool>,
    index_output: bool,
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
    preview_worker: std::thread::JoinHandle<()>,
    thumbnails: mpsc::Receiver<video_export::Poster>,
    poster: Option<video_export::Poster>,
    focus: (f64, f64),
    duration: f64,
    font: HFONT,
    background: HBRUSH,
    dark: bool,
    job: Option<Job>,
    close_after_export: bool,
    cuts: Vec<Span>,
    pending_jump: Option<(i64, std::time::Instant)>,
    inspector: bool,
    has_camera: bool,
    unified: bool,
    playhead: f64,
    drag: Option<filmstrip::Drag>,
    filmstrip: Vec<video_export::Poster>,
    waveform: Vec<f32>,
    timeline_rx: mpsc::Receiver<video_export::TimelineMedia>,
    timeline_loading: bool,
    timeline_cancelled: Arc<AtomicBool>,
    timeline_dirty: bool,
}

thread_local! {
    static STUDIO: RefCell<Option<Studio>> = const { RefCell::new(None) };
}

pub(super) fn close() {
    let hwnd = STUDIO.with_borrow(|slot| {
        let studio = slot.as_ref()?;
        if let Some(job) = &studio.job {
            job.cancel.store(true, Ordering::Release);
        }
        Some(studio.hwnd)
    });
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

pub(super) fn handle_message(msg: &MSG) -> bool {
    let window = STUDIO.with_borrow(|slot| slot.as_ref().map(|studio| studio.hwnd));
    window.is_some_and(|window| unsafe { IsDialogMessageW(window, msg).as_bool() })
}

pub(super) fn show(path: &str) {
    if let Some((window, exporting, same)) = STUDIO.with_borrow(|slot| {
        slot.as_ref().map(|studio| {
            (
                studio.hwnd,
                studio.job.is_some(),
                studio.path == Path::new(path),
            )
        })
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
        crate::capture_error(
            &t(
                "Não foi possível abrir o estúdio de vídeo.",
                "Couldn’t open Video Studio.",
                "Impossible d’ouvrir le studio vidéo.",
            ),
            &error.to_string(),
        );
    }
}

unsafe fn create(path: &str, dark: bool) -> Result<()> {
    let hi = GetModuleHandleW(None)?;
    let controls = INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_BAR_CLASSES,
    };
    let _ = InitCommonControlsEx(&controls);
    let wc = WNDCLASSW {
        hInstance: hi.into(),
        lpszClassName: CLASS,
        lpfnWndProc: Some(wnd_proc),
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        hbrBackground: GetSysColorBrush(COLOR_WINDOW),
        ..Default::default()
    };
    RegisterClassW(&wc);
    let wc_video = WNDCLASSW {
        hInstance: hi.into(),
        lpszClassName: VIDEO_CLASS,
        lpfnWndProc: Some(video_proc),
        hCursor: LoadCursorW(None, IDC_CROSS)?,
        ..Default::default()
    };
    RegisterClassW(&wc_video);
    RegisterClassW(&WNDCLASSW {
        hInstance: hi.into(),
        lpszClassName: filmstrip::CLASS,
        lpfnWndProc: Some(filmstrip::proc),
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        ..Default::default()
    });
    let unified = comum::barramac::ligar() && comum::semaforo::aqua();
    let title = wz(&t("Estúdio de vídeo", "Video Studio", "Studio vidéo"));
    let mut point = POINT::default();
    let _ = GetCursorPos(&mut point);
    let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY);
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = GetMonitorInfoW(monitor, &mut info);
    let work = info.rcWork;
    let (mut dpi_x, mut dpi_y) = (96, 96);
    let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    let px = |n: i32| n * dpi_x as i32 / 96;
    let width = px(905).min(work.right - work.left);
    let height = px(605).min(work.bottom - work.top);
    let hwnd = CreateWindowExW(
        WS_EX_CONTROLPARENT,
        CLASS,
        pc(&title),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        work.left + (work.right - work.left - width) / 2,
        work.top + (work.bottom - work.top - height) / 2,
        width,
        height,
        None,
        None,
        hi,
        None,
    )?;
    let enabled = BOOL::from(dark);
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWINDOWATTRIBUTE(20),
        (&enabled as *const BOOL).cast(),
        4,
    );

    child(hwnd, VIDEO_CLASS, "", VIDEO, WINDOW_STYLE(0), false);
    let video = child(hwnd, w!("STATIC"), "", PLAYER_HOST, WINDOW_STYLE(0), false);
    let _ = ShowWindow(video, SW_HIDE);
    let mut player: Option<IMFPMediaPlayer> = None;
    if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
        let _ = DestroyWindow(hwnd);
        return Err(error);
    }
    if let Err(error) = MFPCreateMediaPlayer(
        pc(&wz(path)),
        false,
        MFP_CREATION_OPTIONS(0),
        None::<&IMFPMediaPlayerCallback>,
        video,
        Some(&mut player),
    ) {
        let _ = DestroyWindow(hwnd);
        let _ = MFShutdown();
        return Err(error);
    }
    let Some(player) = player else {
        let _ = DestroyWindow(hwnd);
        let _ = MFShutdown();
        return Err(E_FAIL.into());
    };
    let font = studio_font(GetDpiForWindow(hwnd).max(96) as i32);
    let background = CreateSolidBrush(if dark {
        COLORREF(0x00232325)
    } else {
        COLORREF(0x00f6f5f4)
    });
    let (preview, requests) = mpsc::channel();
    let (timeline_tx, timeline_rx) = mpsc::channel();
    let timeline_path = PathBuf::from(path);
    let timeline_cancelled = Arc::new(AtomicBool::new(false));
    let cancelled = timeline_cancelled.clone();
    std::thread::spawn(move || {
        let _ = video_export::timeline_media(&timeline_path, timeline_tx, &cancelled);
    });
    let (frames, thumbnails) = mpsc::channel();
    let movie = PathBuf::from(path);
    let has_cursor_track = crate::pointer_trace::path(&movie).is_file();
    let has_camera = camera_recording::path(&movie).is_file();
    let preview_path = movie.clone();
    let preview_worker = std::thread::spawn(move || {
        let _ = video_export::preview_frames(&preview_path, requests, frames);
    });
    STUDIO.set(Some(Studio {
        hwnd,
        player,
        path: movie,
        preview,
        preview_worker,
        thumbnails,
        poster: None,
        focus: (0.5, 0.5),
        duration: 0.0,
        font,
        background,
        dark,
        job: None,
        close_after_export: false,
        cuts: Vec::new(),
        pending_jump: None,
        inspector: false,
        has_camera,
        unified,
        playhead: 0.0,
        drag: None,
        filmstrip: Vec::new(),
        waveform: Vec::new(),
        timeline_rx,
        timeline_loading: true,
        timeline_cancelled,
        timeline_dirty: true,
    }));
    if unified {
        let _ = SetPropW(hwnd, w!("WacOSBarraUnificada"), HANDLE(46 as *mut _));
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    let name = Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    for (id, caption) in [
        (
            201,
            if unified {
                t("Estúdio de vídeo", "Video Studio", "Studio vidéo")
            } else {
                name.into_owned()
            },
        ),
        (202, t("Recorte", "Trim", "Découpage")),
        (203, t("Início (s)", "Start (s)", "Début (s)")),
        (204, t("Fim (s)", "End (s)", "Fin (s)")),
        (205, t("Formato", "Format", "Format")),
        (206, t("Quadros/s", "Frames/sec", "Images/s")),
        (207, t("Altura máxima", "Max. height", "Hauteur max.")),
        (208, t("Proporção", "Aspect ratio", "Proportions")),
        (
            209,
            t("Fundo e margem", "Background and padding", "Fond et marge"),
        ),
        (210, t("Zoom", "Zoom", "Zoom")),
        (211, t("Cursor", "Pointer", "Pointeur")),
        (
            212,
            t("Posição da câmera", "Camera position", "Position caméra"),
        ),
        (213, t("Tamanho", "Size", "Taille")),
        (214, t("Forma", "Shape", "Forme")),
        (215, t("Desfoque", "Motion blur", "Flou cinétique")),
        (216, t("Retirar (s)", "Remove (s)", "Retirer (s)")),
        (CUT_SUMMARY, String::new()),
        (
            STATUS,
            t(
                "Carregando vídeo…",
                "Loading video…",
                "Chargement de la vidéo…",
            ),
        ),
        (TIME, String::new()),
        (VOLUME_LABEL, t("Volume", "Volume", "Volume")),
    ] {
        let label = child(hwnd, w!("STATIC"), &caption, id, SS_LEFTNOWORDWRAP, false);
        if matches!(id, 212..=214) && !has_camera {
            let _ = ShowWindow(label, SW_HIDE);
        }
    }
    for (id, caption) in [
        (PLAY, t("Reproduzir", "Play", "Lire")),
        (IN, t("Marcar início", "Set start", "Définir le début")),
        (OUT, t("Marcar fim", "Set end", "Définir la fin")),
        (EXPORT, export_label()),
        (INSPECTOR, inspector_label(false)),
        (
            CUT_ADD,
            t("Retirar trecho", "Remove range", "Retirer la plage"),
        ),
        (
            CUT_UNDO,
            t("Desfazer corte", "Undo cut", "Annuler la coupe"),
        ),
    ] {
        child(
            hwnd,
            w!("BUTTON"),
            &caption,
            id,
            WINDOW_STYLE(BS_OWNERDRAW as u32),
            true,
        );
    }
    for (id, value) in [
        (START, seconds_label(0.0)),
        (END, String::new()),
        (CUT_START, String::new()),
        (CUT_END, String::new()),
    ] {
        child(
            hwnd,
            w!("EDIT"),
            &value,
            id,
            WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            true,
        );
    }
    let track = child(
        hwnd,
        TRACKBAR_CLASSW,
        &t(
            "Posição no vídeo",
            "Video position",
            "Position dans la vidéo",
        ),
        TIMELINE,
        WINDOW_STYLE(TBS_NOTICKS | TBS_ENABLESELRANGE),
        true,
    );
    SendMessageW(track, TBM_SETRANGEMAX, WPARAM(1), LPARAM(1000));
    child(
        hwnd,
        filmstrip::CLASS,
        &t(
            "Linha do tempo. Setas movem a reprodução. Shift ajusta o início e Ctrl ajusta o fim.",
            "Timeline. Arrows seek. Hold Shift to set the start or Ctrl to set the end.",
            "Chronologie. Les flèches déplacent la tête. Maj règle le début, Ctrl règle la fin.",
        ),
        FILMSTRIP,
        WINDOW_STYLE(0),
        true,
    );
    let volume = child(
        hwnd,
        TRACKBAR_CLASSW,
        &t("Volume", "Volume", "Volume"),
        VOLUME,
        WINDOW_STYLE(TBS_NOTICKS),
        true,
    );
    SendMessageW(volume, TBM_SETRANGEMAX, WPARAM(1), LPARAM(100));
    SendMessageW(volume, TBM_SETPOS, WPARAM(1), LPARAM(100));
    for (id, choices, default) in [
        (FORMAT, vec!["MP4".into(), "GIF".into()], 0),
        (
            FPS,
            ["10", "15", "24", "30", "60"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            3,
        ),
        (
            HEIGHT,
            ["480p", "720p", "1080p", "2160p"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            2,
        ),
        (
            ASPECT,
            vec![
                t("Original", "Original", "Original"),
                "16:9".into(),
                "1:1".into(),
                "9:16".into(),
            ],
            0,
        ),
        (
            BACKGROUND,
            vec![
                t(
                    "Preto · sem margem",
                    "Black · no padding",
                    "Noir · sans marge",
                ),
                t("Grafite", "Graphite", "Graphite"),
                t("Azul", "Blue", "Bleu"),
                t("Claro", "Light", "Clair"),
                t("Gradiente índigo", "Indigo gradient", "Dégradé indigo"),
                t("Gradiente coral", "Coral gradient", "Dégradé corail"),
            ],
            0,
        ),
        (
            ZOOM,
            vec![
                "100%".into(),
                "125%".into(),
                "150%".into(),
                "200%".into(),
                t("Progressivo 150%", "Animated 150%", "Progressif 150 %"),
                t(
                    "Automático pelos cliques",
                    "Automatically follow clicks",
                    "Automatique sur les clics",
                ),
            ],
            0,
        ),
        (
            CURSOR,
            vec![
                t("Oculto", "Hidden", "Masqué"),
                t("Cursor", "Pointer", "Pointeur"),
                t("Cursor grande", "Large pointer", "Grand pointeur"),
                t("Cliques azuis", "Blue clicks", "Clics bleus"),
                t("Cliques laranja", "Orange clicks", "Clics orange"),
                t("Cliques verdes", "Green clicks", "Clics verts"),
                t("Anel azul grande", "Large blue ring", "Grand anneau"),
                t("Pulso laranja", "Orange pulse", "Pulse orange"),
            ],
            0,
        ),
        (
            MOTION,
            vec![
                t("Desligado", "Off", "Désactivé"),
                t("Leve", "Subtle", "Léger"),
                t("Forte", "Strong", "Marqué"),
            ],
            0,
        ),
        (
            CAMERA_CORNER,
            vec![
                t("Oculta", "Hidden", "Masquée"),
                t("Superior esquerda", "Top left", "Haut gauche"),
                t("Superior direita", "Top right", "Haut droit"),
                t("Inferior esquerda", "Bottom left", "Bas gauche"),
                t("Inferior direita", "Bottom right", "Bas droit"),
                t("Tela cheia", "Full frame", "Plein écran"),
            ],
            if has_camera { 4 } else { 0 },
        ),
        (
            CAMERA_SIZE,
            vec![
                t("Pequena", "Small", "Petite"),
                t("Média", "Medium", "Moyenne"),
                t("Grande", "Large", "Grande"),
            ],
            1,
        ),
        (
            CAMERA_SHAPE,
            vec![
                t("Círculo", "Circle", "Cercle"),
                t("Retângulo", "Rectangle", "Rectangle"),
            ],
            0,
        ),
    ] {
        let style = WINDOW_STYLE((CBS_DROPDOWNLIST | CBS_HASSTRINGS | CBS_OWNERDRAWFIXED) as u32)
            | WS_VSCROLL;
        let combo = child(hwnd, w!("COMBOBOX"), "", id, style, true);
        SendMessageW(
            combo,
            CB_SETITEMHEIGHT,
            WPARAM(usize::MAX),
            LPARAM(px(23) as isize),
        );
        for choice in choices
            .into_iter()
            .take(if id == ZOOM && !has_cursor_track {
                5
            } else {
                usize::MAX
            })
        {
            SendMessageW(
                combo,
                CB_ADDSTRING,
                WPARAM(0),
                LPARAM(wz(&choice).as_ptr() as isize),
            );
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

unsafe fn studio_font(dpi: i32) -> HFONT {
    CreateFontW(
        -(14 * dpi / 96),
        0,
        0,
        0,
        FW_NORMAL.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        0,
        0,
        CLEARTYPE_QUALITY.0 as u32,
        0,
        w!("Segoe UI"),
    )
}

unsafe fn child(
    parent: HWND,
    class: PCWSTR,
    name: &str,
    id: u32,
    style: WINDOW_STYLE,
    tab: bool,
) -> HWND {
    let hi = GetModuleHandleW(None).unwrap_or_default();
    let tab = if tab { WS_TABSTOP } else { WINDOW_STYLE(0) };
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        pc(&wz(name)),
        WS_CHILD | WS_VISIBLE | style | tab,
        0,
        0,
        0,
        0,
        parent,
        HMENU(id as usize as *mut _),
        hi,
        None,
    )
    .unwrap_or_default();
    if let Some((font, dark)) =
        STUDIO.with_borrow(|studio| studio.as_ref().map(|studio| (studio.font, studio.dark)))
    {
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
    let Some((inspector, has_camera, unified)) = STUDIO.with_borrow(|slot| {
        slot.as_ref()
            .map(|studio| (studio.inspector, studio.has_camera, studio.unified))
    }) else {
        return;
    };
    let side = px(220);
    let right = rc.right - side - left;
    let canvas = (if inspector {
        right - left * 2
    } else {
        rc.right - left * 2
    })
    .max(100);
    let timeline_height = if inspector { 296 } else { 188 };
    let room = (rc.bottom - px(timeline_height)).max(px(120));
    let frame_bottom = room.min(px(49) + canvas * 10 / 16);
    let put = |id, x, y, w, h| {
        let _ = MoveWindow(control(hwnd, id), x, y, w, h, true);
    };
    let title_left = if unified { px(96) } else { left };
    put(
        201,
        title_left,
        px(13),
        (rc.right - title_left - px(334)).max(12),
        px(24),
    );
    put(INSPECTOR, rc.right - px(321), px(8), px(181), px(32));
    put(EXPORT, rc.right - px(132), px(8), px(114), px(32));
    put(VIDEO, left, px(49), canvas, frame_bottom - px(49));
    put(PLAY, left, frame_bottom + px(5), px(94), px(31));
    put(
        TIMELINE,
        left + px(201),
        frame_bottom + px(5),
        (canvas - px(330)).max(px(20)),
        px(30),
    );
    put(TIME, left + px(102), frame_bottom + px(9), px(97), px(24));
    put(
        VOLUME,
        left + canvas - px(121),
        frame_bottom + px(5),
        px(118),
        px(30),
    );
    let _ = ShowWindow(
        control(hwnd, TIMELINE),
        if inspector { SW_SHOWNA } else { SW_HIDE },
    );
    put(
        VOLUME_LABEL,
        left + canvas - px(175),
        frame_bottom + px(9),
        px(58),
        px(24),
    );
    put(FILMSTRIP, left, frame_bottom + px(40), canvas, px(114));
    put(202, left, frame_bottom + px(158), px(88), px(23));
    put(203, left, frame_bottom + px(181), px(68), px(23));
    put(START, left + px(70), frame_bottom + px(178), px(71), px(27));
    put(IN, left + px(148), frame_bottom + px(178), px(118), px(27));
    put(204, left + px(278), frame_bottom + px(181), px(57), px(23));
    put(END, left + px(336), frame_bottom + px(178), px(71), px(27));
    put(OUT, left + px(414), frame_bottom + px(178), px(118), px(27));
    let row = frame_bottom + px(210);
    put(216, left, row + px(3), px(69), px(23));
    put(CUT_START, left + px(70), row, px(71), px(27));
    put(CUT_END, left + px(147), row, px(71), px(27));
    put(CUT_ADD, left + px(224), row, px(125), px(27));
    put(CUT_UNDO, left + px(355), row, px(132), px(27));
    put(CUT_SUMMARY, left, row + px(31), canvas, px(23));
    let row_height = ((rc.bottom - px(101)) / 7).clamp(px(43), px(62));
    for id in [
        202,
        203,
        START,
        IN,
        204,
        END,
        OUT,
        216,
        CUT_START,
        CUT_END,
        CUT_ADD,
        CUT_UNDO,
        CUT_SUMMARY,
    ] {
        let _ = ShowWindow(
            control(hwnd, id),
            if inspector { SW_SHOWNA } else { SW_HIDE },
        );
    }
    let gap = px(12);
    let half = (side - gap) / 2;
    for (row, entries) in [
        [(205, FORMAT), (206, FPS)],
        [(207, HEIGHT), (208, ASPECT)],
        [(209, BACKGROUND), (0, 0)],
        [(210, ZOOM), (0, 0)],
        [(211, CURSOR), (215, MOTION)],
        [(212, CAMERA_CORNER), (0, 0)],
        [(213, CAMERA_SIZE), (214, CAMERA_SHAPE)],
    ]
    .into_iter()
    .enumerate()
    {
        let y = px(46) + row as i32 * row_height;
        let paired = entries[1].0 != 0;
        for (i, (label, combo)) in entries
            .into_iter()
            .enumerate()
            .filter(|(_, (label, _))| *label != 0)
        {
            let x = right + (half + gap) * i as i32;
            let width = if paired { half } else { side };
            put(label, x, y, width, px(22));
            put(combo, x, y + px(23), width, px(180));
            let visible = inspector
                && (has_camera || !matches!(combo, CAMERA_CORNER | CAMERA_SIZE | CAMERA_SHAPE));
            let _ = ShowWindow(
                control(hwnd, label),
                if visible { SW_SHOWNA } else { SW_HIDE },
            );
            let _ = ShowWindow(
                control(hwnd, combo),
                if visible { SW_SHOWNA } else { SW_HIDE },
            );
        }
    }
    put(
        STATUS,
        left,
        rc.bottom - px(28),
        rc.right - 2 * left,
        px(26),
    );
}

fn player() -> Option<IMFPMediaPlayer> {
    STUDIO.with_borrow(|studio| studio.as_ref().map(|studio| studio.player.clone()))
}

fn set_text(hwnd: HWND, text: &str) {
    unsafe {
        let _ = SetWindowTextW(hwnd, pc(&wz(text)));
    }
}

fn read_seconds(hwnd: HWND, id: u32) -> Option<f64> {
    let mut buffer = [0; 32];
    let count = unsafe { GetWindowTextW(control(hwnd, id), &mut buffer) };
    from_w(&buffer[..count as usize])
        .trim()
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
}

fn seconds_label(seconds: f64) -> String {
    let number = format!("{seconds:.2}");
    if matches!(
        comum::idioma::current(),
        comum::idioma::FR | comum::idioma::PT
    ) {
        number.replace('.', ",")
    } else {
        number
    }
}

unsafe fn paint_slider(draw: &NMCUSTOMDRAW, dark: bool) -> LRESULT {
    if draw.dwDrawStage == CDDS_PREPAINT {
        return LRESULT(CDRF_NOTIFYITEMDRAW as isize);
    }
    if draw.dwDrawStage != CDDS_ITEMPREPAINT {
        return LRESULT(CDRF_DODEFAULT as isize);
    }
    let dpi = GetDpiForWindow(draw.hdr.hwndFrom).max(96) as i32;
    let px = |n: i32| (n * dpi / 96).max(1);
    let r = draw.rc;
    let (x, y) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    let dc = draw.hdc;
    match draw.dwItemSpec as u32 {
        TBCD_CHANNEL => {
            let paint = |r: RECT, color| {
                let brush = CreateSolidBrush(color);
                FillRect(dc, &r, brush);
                let _ = DeleteObject(brush);
            };
            let bar = RECT {
                top: y - px(1),
                bottom: y + px(1),
                ..r
            };
            paint(
                bar,
                if dark {
                    COLORREF(0x005f5e67)
                } else {
                    COLORREF(0x00c5c3cb)
                },
            );
            let mut thumb = RECT::default();
            SendMessageW(
                draw.hdr.hwndFrom,
                TBM_GETTHUMBRECT,
                WPARAM(0),
                LPARAM((&mut thumb as *mut RECT) as isize),
            );
            let x = ((thumb.left + thumb.right) / 2).clamp(r.left, r.right);
            if x > r.left {
                paint(
                    RECT { right: x, ..bar },
                    if dark {
                        COLORREF(0x00c4bbc5)
                    } else {
                        COLORREF(0x00b16a32)
                    },
                );
            }
        }
        TBCD_THUMB => {
            let radius = px(5);
            let brush = CreateSolidBrush(if dark {
                COLORREF(0x00f6f4f8)
            } else {
                COLORREF(0x00ab6518)
            });
            let old_brush = SelectObject(dc, brush);
            let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
            let _ = Ellipse(dc, x - radius, y - radius, x + radius, y + radius);
            SelectObject(dc, old_pen);
            SelectObject(dc, old_brush);
            let _ = DeleteObject(brush);
        }
        _ => return LRESULT(CDRF_DODEFAULT as isize),
    }
    LRESULT(CDRF_SKIPDEFAULT as isize)
}

fn export_label() -> String {
    t("Exportar", "Export", "Exporter")
}

fn inspector_label(open: bool) -> String {
    if open {
        t("Ocultar ajustes", "Hide settings", "Masquer les réglages")
    } else {
        t(
            "Ajustes de edição",
            "Editing settings",
            "Réglages de montage",
        )
    }
}
fn position(player: &IMFPMediaPlayer) -> f64 {
    unsafe {
        player
            .GetPosition(&GUID::zeroed())
            .ok()
            .and_then(|v| i64::try_from(&v).ok())
            .unwrap_or(0) as f64
            / 1e7
    }
}

fn seek(player: &IMFPMediaPlayer, at: f64) {
    unsafe {
        let _ = player.SetPosition(&GUID::zeroed(), &PROPVARIANT::from((at * 1e7) as i64));
    }
}

fn combo(hwnd: HWND, id: u32) -> usize {
    unsafe {
        SendMessageW(control(hwnd, id), CB_GETCURSEL, WPARAM(0), LPARAM(0))
            .0
            .max(0) as usize
    }
}

fn settings(hwnd: HWND, start: f64, end: f64) -> Settings {
    let bg = combo(hwnd, BACKGROUND);
    let zoom = combo(hwnd, ZOOM);
    let camera = [
        None,
        Some(Corner::TopLeft),
        Some(Corner::TopRight),
        Some(Corner::BottomLeft),
        Some(Corner::BottomRight),
        Some(Corner::FullFrame),
    ][combo(hwnd, CAMERA_CORNER)]
    .map(|corner| Appearance {
        corner,
        size: [0.15, 0.22, 0.30][combo(hwnd, CAMERA_SIZE)],
        round: combo(hwnd, CAMERA_SHAPE) == 0,
    });
    Settings {
        start,
        end,
        format: if combo(hwnd, FORMAT) == 1 {
            Format::Gif
        } else {
            Format::Mp4
        },
        fps: [10, 15, 24, 30, 60][combo(hwnd, FPS)],
        max_height: [480, 720, 1080, 2160][combo(hwnd, HEIGHT)],
        aspect: [
            Aspect::Source,
            Aspect::Wide,
            Aspect::Square,
            Aspect::Portrait,
        ][combo(hwnd, ASPECT)],
        background: [
            [0, 0, 0],
            [46, 39, 36],
            [125, 64, 30],
            [244, 241, 238],
            [125, 46, 73],
            [88, 85, 219],
        ][bg],
        background_alt: [
            None,
            None,
            None,
            None,
            Some([78, 42, 37]),
            Some([76, 158, 255]),
        ][bg],
        padding: if bg == 0 { 0.0 } else { 0.12 },
        zoom: [1.0, 1.25, 1.5, 2.0, 1.5, 1.65][zoom],
        automatic_zoom: zoom == 5,
        ramp_zoom: zoom == 4,
        cursor: [
            CursorStyle::Hidden,
            CursorStyle::Arrow,
            CursorStyle::LargeArrow,
            CursorStyle::BlueClicks,
            CursorStyle::OrangeClicks,
            CursorStyle::GreenClicks,
            CursorStyle::LargeBlueClicks,
            CursorStyle::OrangePulse,
        ][combo(hwnd, CURSOR)],
        camera,
        motion: [0, 18, 35][combo(hwnd, MOTION)],
        focus: STUDIO.with_borrow(|slot| {
            slot.as_ref()
                .map(|studio| studio.focus)
                .unwrap_or((0.5, 0.5))
        }),
    }
}

fn request_preview(window: HWND, at: f64) {
    let settings = settings(
        window,
        read_seconds(window, START).unwrap_or(0.0),
        read_seconds(window, END).unwrap_or(0.0),
    );
    STUDIO.with_borrow(|slot| {
        if let Some(studio) = slot.as_ref() {
            let _ = studio.preview.send((at, settings));
        }
    });
}

fn studio_timeline(hwnd: HWND) -> Timeline {
    let start = read_seconds(hwnd, START).unwrap_or(0.0);
    let end = read_seconds(hwnd, END).unwrap_or(0.0);
    STUDIO.with_borrow(|slot| {
        let cuts = slot.as_ref().map(|s| s.cuts.as_slice()).unwrap_or_default();
        Timeline::new(Span::seconds(start, end), cuts)
    })
}

fn update_cut_summary(hwnd: HWND) {
    let summary = STUDIO.with_borrow(|slot| {
        slot.as_ref()
            .map(|s| {
                s.cuts
                    .iter()
                    .map(|cut| {
                        let seconds = |value| seconds_label(value as f64 / TICKS as f64);
                        format!("{}–{} s", seconds(cut.start), seconds(cut.end))
                    })
                    .collect::<Vec<_>>()
                    .join("  ·  ")
            })
            .unwrap_or_default()
    });
    set_text(control(hwnd, CUT_SUMMARY), &summary);
}

fn remove_range(hwnd: HWND, cut: Span) -> bool {
    let bounds = Span::seconds(
        read_seconds(hwnd, START).unwrap_or(0.0),
        read_seconds(hwnd, END).unwrap_or(0.0),
    );
    let accepted = STUDIO.with_borrow_mut(|slot| {
        let Some(studio) = slot.as_mut() else {
            return false;
        };
        if cut.start < bounds.start
            || cut.end > bounds.end
            || cut.duration() <= 0
            || studio.cuts.len() >= 128
        {
            return false;
        }
        let previous = Timeline::new(bounds, &studio.cuts).duration();
        studio.cuts.push(cut);
        let length = Timeline::new(bounds, &studio.cuts).duration();
        if length == previous || length <= TICKS / 100 {
            studio.cuts.pop();
            return false;
        }
        true
    });
    if accepted {
        update_cut_summary(hwnd);
        set_text(control(hwnd, STATUS), "");
    }
    accepted
}

fn export(hwnd: HWND) {
    let Some((source, duration, busy, cuts)) = STUDIO.with_borrow(|slot| {
        slot.as_ref()
            .map(|s| (s.path.clone(), s.duration, s.job.is_some(), s.cuts.clone()))
    }) else {
        return;
    };
    if busy {
        STUDIO.with_borrow(|slot| {
            if let Some(job) = slot.as_ref().and_then(|s| s.job.as_ref()) {
                job.cancel.store(true, Ordering::Release);
            }
        });
        return;
    }
    let start = read_seconds(hwnd, START).unwrap_or(-1.0);
    let end = read_seconds(hwnd, END).unwrap_or(0.0);
    if start < 0.0 || end <= start || end > duration + 0.02 {
        set_text(
            control(hwnd, STATUS),
            &t(
                "Escolha um início e um fim válidos.",
                "Choose valid start and end times.",
                "Choisissez un début et une fin valides.",
            ),
        );
        return;
    }
    if Timeline::new(Span::seconds(start, end), &cuts).duration() <= 0 {
        set_text(
            control(hwnd, STATUS),
            &t(
                "Nenhum trecho restou para exportar.",
                "No video remains to export.",
                "Il ne reste aucun passage à exporter.",
            ),
        );
        return;
    }
    let settings = settings(hwnd, start, end);
    let format = settings.format;
    let ext = format.extension();
    let original = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Video");
    let pattern = format!("*.{ext}");
    let basename = format!("{original} - {}", t("editado", "edited", "montage"));
    let Some(path) = pick_file(
        true,
        &[(if format == Format::Gif { "GIF" } else { "MP4" }, &pattern)],
        Some(ext),
        Some(&basename),
    ) else {
        return;
    };
    let output = PathBuf::from(path);
    if !output
        .extension()
        .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case(ext))
    {
        set_text(
            control(hwnd, STATUS),
            &t(
                "A extensão precisa corresponder ao formato.",
                "Use the extension for the selected format.",
                "L’extension doit correspondre au format choisi.",
            ),
        );
        return;
    }
    if video_export::same_file(&source, &output) {
        set_text(
            control(hwnd, STATUS),
            &t(
                "Escolha um arquivo diferente da gravação original.",
                "Choose a file other than the original recording.",
                "Choisissez un fichier différent de l’enregistrement original.",
            ),
        );
        return;
    }
    start_export(hwnd, source, output, settings, cuts, true);
}

fn start_export(
    hwnd: HWND,
    source: PathBuf,
    output: PathBuf,
    settings: Settings,
    cuts: Vec<Span>,
    index_output: bool,
) {
    if let Some(player) = player() {
        unsafe {
            let _ = player.Pause();
        }
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let (tx, messages) = mpsc::channel();
    std::thread::spawn(move || {
        let mut last = None;
        let result = video_export::save_with_cuts(
            &source,
            &output,
            settings,
            &cuts,
            &worker_cancel,
            |percent| {
                // Progress is naturally bounded to one message per percentage point.
                if last != Some(percent) {
                    let _ = tx.send(ExportStatus::Progress(percent));
                    last = Some(percent);
                }
            },
        );
        let _ = tx.send(ExportStatus::Done(
            result.map(|()| output).map_err(|error| error.to_string()),
        ));
    });
    STUDIO.with_borrow_mut(|slot| {
        if let Some(studio) = slot.as_mut() {
            studio.job = Some(Job {
                messages,
                cancel,
                index_output,
            });
            studio.pending_jump = None;
        }
    });
    set_text(
        control(hwnd, EXPORT),
        &t("Cancelar exportação", "Cancel export", "Annuler l’export"),
    );
    set_text(
        control(hwnd, STATUS),
        &t("Exportando…", "Exporting…", "Export en cours…"),
    );
}

fn tick(hwnd: HWND) {
    let Some(player) = player() else { return };
    let timeline_refresh = STUDIO.with_borrow_mut(|slot| {
        let Some(studio) = slot.as_mut() else {
            return false;
        };
        let mut refresh = std::mem::take(&mut studio.timeline_dirty);
        loop {
            match studio.timeline_rx.try_recv() {
                Ok(video_export::TimelineMedia::Filmstrip(frames)) => studio.filmstrip = frames,
                Ok(video_export::TimelineMedia::Waveform(peaks)) => studio.waveform = peaks,
                Err(mpsc::TryRecvError::Disconnected) => {
                    refresh |= std::mem::take(&mut studio.timeline_loading);
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
            refresh = true;
        }
        refresh
    });
    if timeline_refresh {
        unsafe {
            let _ = InvalidateRect(control(hwnd, FILMSTRIP), None, false);
        }
    }
    let refresh = STUDIO.with_borrow_mut(|slot| {
        let Some(studio) = slot.as_mut() else {
            return false;
        };
        let Some(frame) = studio.thumbnails.try_iter().last() else {
            return false;
        };
        studio.poster = Some(frame);
        true
    });
    if refresh {
        unsafe {
            let _ = InvalidateRect(control(hwnd, VIDEO), None, false);
        }
    }
    let known = STUDIO.with_borrow(|slot| slot.as_ref().map(|s| s.duration).unwrap_or(0.0));
    let duration = if known > 0.0 {
        known
    } else {
        unsafe {
            player
                .GetDuration(&GUID::zeroed())
                .ok()
                .and_then(|v| u64::try_from(&v).ok())
                .unwrap_or(0) as f64
                / TICKS as f64
        }
    };
    let ready = known == 0.0 && duration > 0.0;
    if ready {
        STUDIO.with_borrow_mut(|slot| {
            if let Some(s) = slot.as_mut() {
                s.duration = duration;
            }
        });
        set_text(control(hwnd, STATUS), "");
        set_text(control(hwnd, END), &seconds_label(duration));
    }
    if duration > 0.0 {
        let mut at = position(&player);
        let mut playing = unsafe {
            player
                .GetState()
                .is_ok_and(|s| s == MFP_MEDIAPLAYER_STATE_PLAYING)
        };
        let pending = STUDIO.with_borrow(|slot| slot.as_ref().and_then(|s| s.pending_jump));
        if let Some((target, started)) = pending {
            if (at * TICKS as f64).round() as i64 >= target - TICKS / 200
                || started.elapsed().as_millis() >= 700
            {
                STUDIO.with_borrow_mut(|slot| {
                    if let Some(s) = slot.as_mut() {
                        s.pending_jump = None;
                    }
                });
                unsafe {
                    let _ = player.Play();
                }
            }
            at = target as f64 / TICKS as f64;
            playing = true;
        } else if playing {
            let source = Span::seconds(at, at).start;
            match studio_timeline(hwnd).next_source(source) {
                Some(next) if next > source => {
                    unsafe {
                        let _ = player.Pause();
                    }
                    at = next as f64 / TICKS as f64;
                    seek(&player, at);
                    STUDIO.with_borrow_mut(|slot| {
                        if let Some(s) = slot.as_mut() {
                            s.pending_jump = Some((next, std::time::Instant::now()));
                        }
                    });
                    request_preview(hwnd, at);
                }
                Some(_) => request_preview(hwnd, at),
                None => {
                    unsafe {
                        let _ = player.Pause();
                    }
                    playing = false;
                }
            }
        }
        let slider = control(hwnd, TIMELINE);
        let position = |seconds: f64| (seconds / duration * 1000.0).clamp(0.0, 1000.0) as isize;
        if let (Some(start), Some(end)) = (read_seconds(hwnd, START), read_seconds(hwnd, END)) {
            if start <= end {
                unsafe {
                    SendMessageW(
                        slider,
                        TBM_SETSEL,
                        WPARAM(1),
                        LPARAM(position(start) | (position(end) << 16)),
                    );
                }
            }
        }
        unsafe {
            SendMessageW(slider, TBM_SETPOS, WPARAM(1), LPARAM(position(at)));
        }
        let visible_at = STUDIO.with_borrow_mut(|slot| {
            let Some(studio) = slot.as_mut() else {
                return at;
            };
            if studio.drag.is_none() && (ready || (studio.playhead - at).abs() >= 0.015) {
                studio.playhead = at;
                studio.timeline_dirty = true;
            }
            studio.playhead
        });
        set_text(
            control(hwnd, TIME),
            &format!(
                "{} / {}",
                filmstrip::clock(visible_at),
                filmstrip::clock(duration)
            ),
        );
        let label = if playing {
            t("Pausar", "Pause", "Pause")
        } else {
            t("Reproduzir", "Play", "Lire")
        };
        let mut current = [0; 30];
        let button = control(hwnd, PLAY);
        let count = unsafe { GetWindowTextW(button, &mut current) } as usize;
        if from_w(&current[..count]) != label {
            set_text(button, &label);
        }
    }
    let messages = STUDIO.with_borrow(|slot| {
        slot.as_ref()
            .and_then(|studio| studio.job.as_ref())
            .map(|job| job.messages.try_iter().collect::<Vec<_>>())
            .unwrap_or_default()
    });
    for message in messages {
        match message {
            ExportStatus::Progress(percent) => set_text(
                control(hwnd, STATUS),
                &format!(
                    "{} {percent}%",
                    t("Exportando…", "Exporting…", "Export en cours…")
                ),
            ),
            ExportStatus::Done(result) => {
                let (close, cancelled, index_output) = STUDIO.with_borrow_mut(|slot| {
                    if let Some(studio) = slot.as_mut() {
                        let (cancelled, index_output) = studio
                            .job
                            .take()
                            .map(|job| (job.cancel.load(Ordering::Acquire), job.index_output))
                            .unwrap_or_default();
                        (studio.close_after_export, cancelled, index_output)
                    } else {
                        (false, false, false)
                    }
                });
                if close {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    return;
                }
                set_text(control(hwnd, EXPORT), &export_label());
                let status = match result {
                    Ok(path) => {
                        if index_output {
                            crate::history::remember(&path);
                        }
                        let name = path
                            .file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy();
                        format!(
                            "{} {name}",
                            t("Arquivo salvo:", "Saved:", "Fichier enregistré :")
                        )
                    }
                    Err(_) if cancelled => t(
                        "Exportação cancelada.",
                        "Export cancelled.",
                        "Export annulé.",
                    ),
                    Err(error) => format!(
                        "{} {error}",
                        t(
                            "Falha na exportação.",
                            "Export failed.",
                            "Échec de l’export."
                        )
                    ),
                };
                set_text(control(hwnd, STATUS), &status);
            }
        }
    }
}

fn fit_rect(bounds: RECT, width: usize, height: usize) -> RECT {
    let scale =
        (f64::from(bounds.right) / width as f64).min(f64::from(bounds.bottom) / height as f64);
    let (w, h) = (
        (width as f64 * scale) as i32,
        (height as f64 * scale) as i32,
    );
    let (x, y) = ((bounds.right - w) / 2, (bounds.bottom - h) / 2);
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

unsafe extern "system" fn video_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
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
                                (f64::from(x - rect.left)
                                    / f64::from((rect.right - rect.left).max(1)))
                                .clamp(0.0, 1.0),
                                (f64::from(y - rect.top)
                                    / f64::from((rect.bottom - rect.top).max(1)))
                                .clamp(0.0, 1.0),
                            );
                        }
                    }
                });
                if let Ok(parent) = GetParent(hwnd) {
                    request_preview(parent, position(&player));
                }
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
                        draw_frame(dc, r, poster);
                    }
                });
            }
            let _ = EndPaint(hwnd, &paint);
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    LRESULT(0)
}

unsafe fn draw_frame(dc: HDC, r: RECT, poster: &video_export::Poster) {
    let bmp = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: poster.width as i32,
            biHeight: poster.height as i32,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    SetStretchBltMode(dc, HALFTONE);
    StretchDIBits(
        dc,
        r.left,
        r.top,
        r.right - r.left,
        r.bottom - r.top,
        0,
        0,
        poster.width as i32,
        poster.height as i32,
        Some(poster.pixels.as_ptr().cast()),
        &bmp,
        DIB_RGB_COLORS,
        SRCCOPY,
    );
}

unsafe fn paint_combo(item: &DRAWITEMSTRUCT) {
    let dark = STUDIO.with_borrow(|slot| slot.as_ref().is_some_and(|studio| studio.dark));
    let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
    let disabled = item.itemState.0 & ODS_DISABLED.0 != 0;
    let fill = if selected {
        COLORREF(0x00c85414)
    } else if dark {
        COLORREF(0x00343437)
    } else {
        COLORREF(0x00fcfbfa)
    };
    let brush = CreateSolidBrush(fill);
    FillRect(item.hDC, &item.rcItem, brush);
    let _ = DeleteObject(brush);
    if item.itemID == u32::MAX {
        return;
    }
    let len = SendMessageW(
        item.hwndItem,
        CB_GETLBTEXTLEN,
        WPARAM(item.itemID as usize),
        LPARAM(0),
    )
    .0;
    if len <= 0 {
        return;
    }
    let mut buffer = vec![0; len as usize + 1];
    SendMessageW(
        item.hwndItem,
        CB_GETLBTEXT,
        WPARAM(item.itemID as usize),
        LPARAM(buffer.as_mut_ptr() as isize),
    );
    SetBkMode(item.hDC, TRANSPARENT);
    SetTextColor(
        item.hDC,
        if disabled {
            COLORREF(0x008e8c89)
        } else if selected || dark {
            COLORREF(0x00f9f8f7)
        } else {
            COLORREF(0x00232121)
        },
    );
    let mut text = item.rcItem;
    text.left += 4;
    DrawTextW(
        item.hDC,
        &mut buffer[..len as usize],
        &mut text,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    if item.itemState.0 & ODS_FOCUS.0 != 0 {
        let _ = DrawFocusRect(item.hDC, &item.rcItem);
    }
}

unsafe fn paint_button(item: &DRAWITEMSTRUCT) {
    let Some((dark, background)) =
        STUDIO.with_borrow(|slot| slot.as_ref().map(|studio| (studio.dark, studio.background)))
    else {
        return;
    };
    let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
    let primary = item.CtlID == EXPORT;
    let fill = match (primary, dark, pressed) {
        (true, _, false) => COLORREF(0x00f06309),
        (true, _, true) => COLORREF(0x00c24d07),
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
    let name = from_w(&buffer[..len]);
    let caption = match item.CtlID {
        PLAY if name == t("Pausar", "Pause", "Pause") => format!("Ⅱ  {name}"),
        PLAY => format!("▶  {name}"),
        EXPORT if name == export_label() => format!("↑  {name}"),
        _ => name,
    };
    let mut label = wz(&caption);
    let mut text_rect = r;
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(
        dc,
        if primary || dark {
            COLORREF(0x00ffffff)
        } else {
            COLORREF(0x00232121)
        },
    );
    DrawTextW(
        dc,
        &mut label,
        &mut text_rect,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    if item.itemState.0 & ODS_FOCUS.0 != 0 {
        let rect = RECT {
            left: r.left + 4,
            top: r.top + 4,
            right: r.right - 4,
            bottom: r.bottom - 4,
        };
        let _ = DrawFocusRect(dc, &rect);
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let unified =
        STUDIO.with_borrow(|slot| slot.as_ref().is_some_and(|s| s.unified && s.hwnd == hwnd));
    if unified && msg == WM_NCCALCSIZE && wparam.0 != 0 {
        let nc = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
        let top = nc.rgrc[0].top;
        let result = DefWindowProcW(hwnd, msg, wparam, lparam);
        nc.rgrc[0].top = top;
        if IsZoomed(hwnd).as_bool() {
            let dpi = GetDpiForWindow(hwnd);
            nc.rgrc[0].top += GetSystemMetricsForDpi(SM_CYFRAME, dpi)
                + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
        }
        return result;
    }
    if unified && msg == WM_NCHITTEST {
        let result = DefWindowProcW(hwnd, msg, wparam, lparam);
        if result.0 != HTCLIENT as isize {
            return result;
        }
        let p = comum::app2d::screen_to_client(hwnd, lparam);
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let mut r = RECT::default();
        let _ = GetClientRect(hwnd, &mut r);
        if p.y < 5 * dpi / 96 && !IsZoomed(hwnd).as_bool() {
            return LRESULT(HTTOP as isize);
        }
        if p.y < 45 * dpi / 96 && p.x >= 90 * dpi / 96 && p.x < r.right - 326 * dpi / 96 {
            return LRESULT(HTCAPTION as isize);
        }
        return result;
    }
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
        WM_NOTIFY => {
            if let Some(header) = (lparam.0 as *const NMHDR).as_ref() {
                if header.code == NM_CUSTOMDRAW && matches!(header.idFrom as u32, TIMELINE | VOLUME)
                {
                    let dark = STUDIO.with_borrow(|slot| slot.as_ref().is_some_and(|s| s.dark));
                    return paint_slider(&*(lparam.0 as *const NMCUSTOMDRAW), dark);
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
                if matches!(
                    item.CtlID,
                    PLAY | IN | OUT | EXPORT | INSPECTOR | CUT_ADD | CUT_UNDO
                ) {
                    paint_button(item);
                    return LRESULT(1);
                }
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        WM_ERASEBKGND => {
            if let Some(brush) =
                STUDIO.with_borrow(|slot| slot.as_ref().map(|studio| studio.background))
            {
                let mut rect = RECT::default();
                let _ = GetClientRect(hwnd, &mut rect);
                FillRect(HDC(wparam.0 as *mut _), &rect, brush);
                return LRESULT(1);
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let colors = STUDIO
                .with_borrow(|slot| slot.as_ref().map(|studio| (studio.dark, studio.background)));
            if let Some((dark, brush)) = colors {
                let hdc = HDC(wparam.0 as *mut _);
                let background = if dark {
                    COLORREF(0x00232325)
                } else {
                    COLORREF(0x00f6f5f4)
                };
                SetTextColor(
                    hdc,
                    if dark {
                        COLORREF(0x00f4f3f2)
                    } else {
                        COLORREF(0x00232121)
                    },
                );
                SetBkColor(hdc, background);
                return LRESULT(brush.0 as isize);
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        WM_TIMER if wparam.0 == TIMER => tick(hwnd),
        WM_DPICHANGED => {
            let dpi = hiword(wparam.0).max(96) as i32;
            let font = studio_font(dpi);
            let previous = STUDIO.with_borrow_mut(|slot| {
                slot.as_mut()
                    .map(|studio| std::mem::replace(&mut studio.font, font))
            });
            if let Some(previous) = previous {
                let mut child = GetWindow(hwnd, GW_CHILD).unwrap_or_default();
                while !child.is_invalid() {
                    SendMessageW(child, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(0));
                    child = GetWindow(child, GW_HWNDNEXT).unwrap_or_default();
                }
                let _ = DeleteObject(previous);
            } else {
                let _ = DeleteObject(font);
            }
            let suggested = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        WM_GETMINMAXINFO => {
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            let info = &mut *(lparam.0 as *mut MINMAXINFO);
            info.ptMinTrackSize = POINT {
                x: 810 * dpi / 96,
                y: 545 * dpi / 96,
            };
        }
        WM_COMMAND
            if hiword(wparam.0) == EN_CHANGE as u32 && matches!(loword(wparam.0), START | END) =>
        {
            let filmstrip = control(hwnd, FILMSTRIP);
            if !filmstrip.is_invalid() {
                let _ = InvalidateRect(filmstrip, None, false);
            }
        }
        WM_HSCROLL if HWND(lparam.0 as *mut _) == control(hwnd, VOLUME) => {
            if let Some(player) = player() {
                let volume =
                    SendMessageW(control(hwnd, VOLUME), TBM_GETPOS, WPARAM(0), LPARAM(0)).0;
                let _ = player.SetVolume(volume as f32 / 100.0);
            }
        }
        WM_HSCROLL if HWND(lparam.0 as *mut _) == control(hwnd, TIMELINE) => {
            if let Some(player) = player() {
                let duration = STUDIO
                    .with_borrow(|slot| slot.as_ref().map(|studio| studio.duration).unwrap_or(0.0));
                let position =
                    SendMessageW(control(hwnd, TIMELINE), TBM_GETPOS, WPARAM(0), LPARAM(0)).0;
                let at = duration * position as f64 / 1000.0;
                STUDIO.with_borrow_mut(|slot| {
                    if let Some(s) = slot.as_mut() {
                        s.pending_jump = None;
                    }
                });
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
            if id == INSPECTOR {
                let open = STUDIO.with_borrow_mut(|slot| {
                    let Some(studio) = slot.as_mut() else {
                        return false;
                    };
                    studio.inspector = !studio.inspector;
                    studio.inspector
                });
                set_text(control(hwnd, INSPECTOR), &inspector_label(open));
                layout(hwnd);
                let _ = InvalidateRect(hwnd, None, true);
            }
            if id == EXPORT {
                export(hwnd);
            }
            if id == CUT_ADD {
                let accepted = read_seconds(hwnd, CUT_START)
                    .zip(read_seconds(hwnd, CUT_END))
                    .is_some_and(|(start, end)| remove_range(hwnd, Span::seconds(start, end)));
                if !accepted {
                    set_text(
                        control(hwnd, STATUS),
                        &t(
                            "Escolha um trecho válido dentro dos limites.",
                            "Choose a range inside the trim that leaves some video.",
                            "Choisissez une plage qui laisse une partie de la vidéo.",
                        ),
                    );
                }
            }
            if id == CUT_UNDO {
                STUDIO.with_borrow_mut(|slot| {
                    if let Some(s) = slot.as_mut() {
                        s.cuts.pop();
                    }
                });
                update_cut_summary(hwnd);
            }
            if let Some(player) = player() {
                match id {
                    IN => set_text(control(hwnd, START), &seconds_label(position(&player))),
                    OUT => set_text(control(hwnd, END), &seconds_label(position(&player))),
                    PLAY => {
                        let jumping = STUDIO.with_borrow_mut(|slot| {
                            slot.as_mut()
                                .is_some_and(|s| s.pending_jump.take().is_some())
                        });
                        if jumping
                            || player
                                .GetState()
                                .is_ok_and(|s| s == MFP_MEDIAPLAYER_STATE_PLAYING)
                        {
                            let _ = player.Pause();
                            request_preview(hwnd, position(&player));
                        } else {
                            let at = Span::seconds(position(&player), 0.0).start;
                            let timeline = studio_timeline(hwnd);
                            if let Some(next) =
                                timeline.next_source(at).or_else(|| timeline.next_source(0))
                            {
                                if next != at {
                                    seek(&player, next as f64 / TICKS as f64);
                                    request_preview(hwnd, next as f64 / TICKS as f64);
                                }
                                let _ = player.Play();
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        WM_CLOSE => {
            let pending = STUDIO.with_borrow_mut(|slot| {
                let Some(studio) = slot.as_mut() else {
                    return false;
                };
                if let Some(job) = &studio.job {
                    studio.close_after_export = true;
                    job.cancel.store(true, Ordering::Release);
                    return true;
                }
                false
            });
            if !pending {
                let _ = DestroyWindow(hwnd);
            }
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER);
            if let Some(studio) = STUDIO.take() {
                studio.timeline_cancelled.store(true, Ordering::Release);
                drop(studio.preview);
                let _ = studio.preview_worker.join();
                let _ = studio.player.Shutdown();
                drop(studio.player);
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
    use comum::windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
    };
    use std::time::{Duration, Instant};

    struct TestUi;

    impl TestUi {
        fn start() -> Self {
            unsafe {
                let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            }
            Self
        }
    }

    impl Drop for TestUi {
        fn drop(&mut self) {
            unsafe {
                CoUninitialize();
            }
        }
    }

    fn pump_until(mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if !handle_message(&msg) {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
            if ready() {
                return;
            }
            assert!(Instant::now() < deadline, "Studio operation timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    #[ignore = "opens only Studio with pixels generated by the recorder"]
    fn resident_records_edits_exports_and_reopens_a_synthetic_clip() {
        use crate::recording::{Options, Recording, Source};
        let folder =
            std::env::temp_dir().join(format!("wacos-studio-resident-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let source = folder.join("source.mp4");
        let output = folder.join("cut.mp4");
        std::fs::File::create_new(&source).unwrap();
        let _ui = TestUi::start();
        let bounds = RECT {
            left: 0,
            top: 0,
            right: 320,
            bottom: 240,
        };
        let mut recording = Recording::start_with_options(
            Source::Fixture(bounds),
            source.clone(),
            Options::default(),
        )
        .unwrap();
        pump_until(|| recording.poster().is_some());
        std::thread::sleep(Duration::from_millis(610));
        recording.stop();
        pump_until(|| {
            recording.result().is_some_and(|result| {
                result.unwrap();
                true
            })
        });
        show(&source.to_string_lossy());
        pump_until(|| {
            STUDIO.with_borrow(|slot| {
                slot.as_ref()
                    .is_some_and(|studio| studio.duration >= 0.55 && studio.poster.is_some())
            })
        });
        let hwnd = STUDIO.with_borrow(|slot| slot.as_ref().unwrap().hwnd);
        set_text(control(hwnd, CUT_START), "0,12");
        set_text(control(hwnd, CUT_END), "0.44");
        unsafe {
            SendMessageW(hwnd, WM_COMMAND, WPARAM(CUT_ADD as usize), LPARAM(0));
        }
        assert_eq!(
            STUDIO.with_borrow(|slot| slot.as_ref().unwrap().cuts.len()),
            1
        );
        assert!(studio_timeline(hwnd).duration() < TICKS / 2);
        unsafe {
            SendMessageW(hwnd, WM_COMMAND, WPARAM(CUT_UNDO as usize), LPARAM(0));
        }
        assert_eq!(
            STUDIO.with_borrow(|slot| slot.as_ref().unwrap().cuts.len()),
            0
        );
        unsafe {
            SendMessageW(hwnd, WM_COMMAND, WPARAM(CUT_ADD as usize), LPARAM(0));
        }
        let preview = player().unwrap();
        let mut jumped = false;
        unsafe {
            SendMessageW(hwnd, WM_COMMAND, WPARAM(PLAY as usize), LPARAM(0));
        }
        pump_until(|| {
            jumped |= STUDIO.with_borrow(|slot| {
                slot.as_ref()
                    .is_some_and(|studio| studio.pending_jump.is_some())
            });
            jumped && position(&preview) >= 0.44
        });
        drop(preview);
        let end = read_seconds(hwnd, END).unwrap();
        start_export(
            hwnd,
            source.clone(),
            output.clone(),
            settings(hwnd, 0.0, end),
            vec![Span::seconds(0.12, 0.44)],
            false,
        );
        pump_until(|| {
            STUDIO.with_borrow(|slot| slot.as_ref().is_some_and(|studio| studio.job.is_none()))
        });
        assert!(output.is_file());
        show(&output.to_string_lossy());
        pump_until(|| {
            STUDIO.with_borrow(|slot| {
                slot.as_ref().is_some_and(|studio| {
                    studio.path == output && studio.duration > 0.0 && studio.poster.is_some()
                })
            })
        });
        assert!(STUDIO.with_borrow(|slot| slot.as_ref().unwrap().duration) < 0.5);
        close();
        assert!(STUDIO.with_borrow(|slot| slot.is_none()));
        std::fs::remove_file(source).unwrap();
        std::fs::remove_file(output).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }

    #[test]
    #[ignore = "opens only Studio with a synthetic video; optional WACOS_STUDIO_TEST_OUTPUT directory"]
    fn studio_shows_a_synthetic_clip_in_both_themes() {
        let directory =
            std::env::temp_dir().join(format!("wacos-studio-ui-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let source = directory.join("Essai de montage · mire synthétique.mp4");
        let worker_path = source.clone();
        std::thread::spawn(move || {
            use crate::recording::{Encoder, MediaFoundation};
            let _mf = MediaFoundation::start().unwrap();
            let (width, height) = (512, 288);
            let mut writer =
                Encoder::with_fps(&worker_path, width as i32, height as i32, true, 24).unwrap();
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
            for i in 0..48 {
                writer.write(&frame, i * 10_000_000 / 24).unwrap();
                let tone = (0..2_000)
                    .flat_map(|sample| {
                        let time = (i * 2_000 + sample) as f32 / 48_000.0;
                        let amplitude = 0.6 + 0.4 * (time * 7.0).sin();
                        let value =
                            (16_000.0 * amplitude * (time * std::f32::consts::TAU * 420.0).sin())
                                as i16;
                        let [a, b] = value.to_le_bytes();
                        [a, b, a, b]
                    })
                    .collect::<Vec<_>>();
                writer.write_audio(&tone, i * 2_000).unwrap();
            }
            writer.finish().unwrap();
            let camera = camera_recording::path(&worker_path);
            std::fs::create_dir(camera.parent().unwrap()).unwrap();
            let mut writer = Encoder::with_fps(&camera, 160, 120, false, 24).unwrap();
            let pixels = [63, 206, 164, 255].repeat(160 * 120);
            for i in 0..48 {
                writer.write(&pixels, i * 10_000_000 / 24).unwrap();
            }
            writer.finish().unwrap();
        })
        .join()
        .unwrap();
        let _ui = TestUi::start();
        for dark in [false, true] {
            unsafe {
                create(&source.to_string_lossy(), dark).unwrap();
                let hwnd = STUDIO.with_borrow(|slot| slot.as_ref().unwrap().hwnd);
                let pump = |time| {
                    let start = Instant::now();
                    loop {
                        let mut msg = MSG::default();
                        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                            if !handle_message(&msg) {
                                let _ = TranslateMessage(&msg);
                                DispatchMessageW(&msg);
                            }
                        }
                        if start.elapsed() >= time {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                };
                pump(Duration::from_secs(1));
                assert!(STUDIO.with_borrow(|slot| slot.as_ref().unwrap().duration) > 1.8);
                pump_until(|| {
                    STUDIO.with_borrow(|slot| {
                        let studio = slot.as_ref().unwrap();
                        !studio.filmstrip.is_empty()
                            && studio.waveform.iter().filter(|&&peak| peak >= 0.05).count() > 200
                    })
                });
                let player = player().unwrap();
                SendMessageW(
                    control(hwnd, CAMERA_CORNER),
                    CB_SETCURSEL,
                    WPARAM(1),
                    LPARAM(0),
                );
                SendMessageW(
                    control(hwnd, CAMERA_SHAPE),
                    CB_SETCURSEL,
                    WPARAM(1),
                    LPARAM(0),
                );
                SendMessageW(hwnd, WM_COMMAND, WPARAM(PLAY as usize), LPARAM(0));
                pump(Duration::from_millis(450));
                assert!(
                    position(&player) > 0.2,
                    "playback should advance with a hidden native video host"
                );
                SendMessageW(hwnd, WM_COMMAND, WPARAM(PLAY as usize), LPARAM(0));
                pump(Duration::from_millis(250));
                assert!(STUDIO.with_borrow(|slot| slot.as_ref().unwrap().poster.is_some()));
                let rail = control(hwnd, FILMSTRIP);
                let mut rail_bounds = RECT::default();
                let _ = GetClientRect(rail, &mut rail_bounds);
                let scale = GetDpiForWindow(rail).max(96) as i32;
                let pack = |x: i32, y: i32| LPARAM((x | (y << 16)) as isize);
                SendMessageW(
                    rail,
                    WM_LBUTTONDOWN,
                    WPARAM(1),
                    pack(13 * scale / 96, 46 * scale / 96),
                );
                SendMessageW(
                    rail,
                    WM_MOUSEMOVE,
                    WPARAM(1),
                    pack(rail_bounds.right / 4, 46 * scale / 96),
                );
                SendMessageW(
                    rail,
                    WM_LBUTTONUP,
                    WPARAM(0),
                    pack(rail_bounds.right / 4, 46 * scale / 96),
                );
                assert!(read_seconds(hwnd, START).unwrap() > 0.2);
                assert!(read_seconds(hwnd, END).unwrap() > 1.8);
                pump(Duration::from_millis(100));
                if let Some(output) = std::env::var_os("WACOS_STUDIO_TEST_OUTPUT") {
                    use comum::windows::Win32::Graphics::Imaging::*;
                    use comum::windows::Win32::System::Com::{
                        CoCreateInstance, CLSCTX_INPROC_SERVER,
                    };
                    let frame = crate::wgc_capture(hwnd, crate::efb_of(hwnd), None)
                        .expect("Studio test window");
                    let wic: IWICImagingFactory = CoCreateInstance(
                        &CLSID_WICImagingFactory,
                        None::<&IUnknown>,
                        CLSCTX_INPROC_SERVER,
                    )
                    .unwrap();
                    let bitmap = wic
                        .CreateBitmapFromMemory(
                            frame.w as u32,
                            frame.h as u32,
                            &GUID_WICPixelFormat32bppBGRA,
                            frame.w as u32 * 4,
                            &frame.px,
                        )
                        .unwrap();
                    let path = PathBuf::from(output).join(if dark {
                        "studio-sombre.png"
                    } else {
                        "studio-clair.png"
                    });
                    let stream = wic.CreateStream().unwrap();
                    stream
                        .InitializeFromFilename(pc(&wz(&path.to_string_lossy())), GENERIC_WRITE.0)
                        .unwrap();
                    let encoder = wic
                        .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())
                        .unwrap();
                    encoder
                        .Initialize(&stream, WICBitmapEncoderNoCache)
                        .unwrap();
                    let mut frame = None;
                    encoder
                        .CreateNewFrame(&mut frame, std::ptr::null_mut())
                        .unwrap();
                    let frame = frame.unwrap();
                    frame.Initialize(None).unwrap();
                    let (mut width, mut height) = (0, 0);
                    bitmap.GetSize(&mut width, &mut height).unwrap();
                    frame.SetSize(width, height).unwrap();
                    let mut pixel_format = GUID_WICPixelFormat32bppBGRA;
                    frame.SetPixelFormat(&mut pixel_format).unwrap();
                    frame.WriteSource(&bitmap, std::ptr::null()).unwrap();
                    frame.Commit().unwrap();
                    encoder.Commit().unwrap();
                }
                let _ = DestroyWindow(hwnd);
            }
        }
        let camera = camera_recording::path(&source);
        std::fs::remove_file(&camera).unwrap();
        std::fs::remove_dir(camera.parent().unwrap()).unwrap();
        std::fs::remove_file(source).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
}
