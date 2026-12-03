//! Grava a seleção em MP4 H.264 pelo Media Foundation.

use comum::windows::core::{GUID, PCWSTR};
use comum::windows::Win32::Foundation::{HWND, RECT};
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::Media::Audio::*;
use comum::windows::Win32::Media::MediaFoundation::*;
use comum::windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use comum::windows::Win32::System::Performance::{
    QueryPerformanceCounter, QueryPerformanceFrequency,
};
use comum::windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use std::collections::VecDeque;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use std::{ptr, slice};

#[path = "window_recording.rs"]
mod window_recording;
use window_recording::WindowCapture;
#[path = "camera_recording.rs"]
pub(crate) mod camera_recording;
use crate::video_export::GifWriter;
use camera_recording::{Camera, CAMERA_HEIGHT, CAMERA_WIDTH};

const FPS: u32 = 30;
#[cfg(test)]
const FRAME_DURATION: i64 = 10_000_000 / FPS as i64; // unidades de 100 ns
const RUN: u8 = 0;
const STOP: u8 = 1;
const CANCEL: u8 = 2;
const TICKS_PER_SECOND: i64 = 10_000_000;
pub(super) const AUDIO_RATE: u32 = 48_000;
const AUDIO_CHANNELS: u16 = 2;
pub(super) const AUDIO_FRAME_BYTES: usize = AUDIO_CHANNELS as usize * 2;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum RecordingAudio {
    #[default]
    Off,
    Microphone,
    System,
    MicrophoneAndSystem,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum RecordingQuality {
    #[default]
    Efficient,
    Original,
}

#[derive(Clone, Copy)]
pub(super) struct Options {
    pub audio: RecordingAudio,
    pub quality: RecordingQuality,
    pub pointer: bool,
    pub camera: bool,
    pub camera_id: u64,
    pub presentation: bool,
    pub keys: bool,
    pub fps: u32,
    pub gif: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            audio: RecordingAudio::Off,
            quality: RecordingQuality::Efficient,
            pointer: false,
            camera: false,
            camera_id: 0,
            presentation: false,
            keys: false,
            fps: FPS,
            gif: false,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Source {
    Screen(RECT),
    Window {
        handle: isize,
        process: u32,
        bounds: RECT,
    },
    #[cfg(test)]
    Fixture(RECT),
}

pub struct Recording {
    control: Arc<AtomicU8>,
    paused: Arc<AtomicBool>,
    thread: JoinHandle<()>,
    finished: mpsc::Receiver<Result<(), String>>,
    poster: mpsc::Receiver<(i32, i32, Vec<u8>)>,
    result_delivered: bool,
}

impl Recording {
    /// O caminho pertence a esta gravação. Os limites são pixels físicos e podem ter origem negativa.
    pub fn start_with_options(
        source: Source,
        path: PathBuf,
        options: Options,
    ) -> Result<Self, String> {
        let control = Arc::new(AtomicU8::new(RUN));
        let worker_control = Arc::clone(&control);
        let paused = Arc::new(AtomicBool::new(false));
        let worker_paused = Arc::clone(&paused);
        let (sender, finished) = mpsc::channel();
        let (poster_sender, poster) = mpsc::channel();
        let output = Output::new(path);
        let thread = thread::Builder::new()
            .name("wacos-recording".into())
            .spawn(move || {
                let result = run(
                    source,
                    output,
                    options,
                    &worker_control,
                    &worker_paused,
                    poster_sender,
                );
                let _ = sender.send(result);
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            control,
            paused,
            thread,
            finished,
            poster,
            result_delivered: false,
        })
    }

    pub fn stop(&self) {
        let _ = self
            .control
            .compare_exchange(RUN, STOP, Ordering::AcqRel, Ordering::Acquire);
        self.thread.thread().unpark();
    }

    pub fn cancel(&self) {
        self.control.store(CANCEL, Ordering::Release);
        self.thread.thread().unpark();
    }

    pub fn pause(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
        self.thread.thread().unpark();
    }

    pub fn result(&mut self) -> Option<Result<(), String>> {
        if self.result_delivered {
            return None;
        }
        let result = match self.finished.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("A gravação foi interrompida.".into()),
        };
        self.result_delivered = true;
        Some(result)
    }

    /// O primeiro quadro, em BGRA opaco de cima para baixo, disponível uma vez.
    pub fn poster(&self) -> Option<(i32, i32, Vec<u8>)> {
        self.poster.try_recv().ok()
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        if !self.result_delivered {
            self.cancel();
        }
    }
}

struct Output {
    path: PathBuf,
    saved: bool,
    camera_path: Option<PathBuf>,
}

impl Output {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            saved: false,
            camera_path: None,
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if !self.saved {
            let _ = std::fs::remove_file(&self.path);
            if let Some(camera) = &self.camera_path {
                let _ = std::fs::remove_file(camera);
            }
        }
    }
}

fn output_dimensions(width: i32, height: i32, quality: RecordingQuality) -> Option<(i32, i32)> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let (long, short) = match quality {
        RecordingQuality::Efficient => (1920.0, 1080.0),
        RecordingQuality::Original => (3840.0, 2160.0),
    };
    let (limit_w, limit_h) = if width >= height {
        (long, short)
    } else {
        (short, long)
    };
    let scale = (limit_w / f64::from(width))
        .min(limit_h / f64::from(height))
        .min(1.0);
    // O encoder H.264 precisa de dimensões pares.
    let even = |size| ((f64::from(size) * scale).round() as i32 & !1).max(2);
    Some((even(width), even(height)))
}

fn run(
    source: Source,
    mut output: Output,
    mut options: Options,
    control: &AtomicU8,
    paused: &AtomicBool,
    poster: mpsc::Sender<(i32, i32, Vec<u8>)>,
) -> Result<(), String> {
    if control.load(Ordering::Acquire) == CANCEL {
        return Err("Gravação cancelada.".into());
    }
    let rect = match source {
        Source::Screen(rect) => rect,
        Source::Window { bounds, .. } => bounds,
        #[cfg(test)]
        Source::Fixture(bounds) => bounds,
    };
    let (mut width, mut height) = output_dimensions(
        rect.right - rect.left,
        rect.bottom - rect.top,
        options.quality,
    )
    .ok_or("A área de gravação está vazia.")?;
    let mut fps = if matches!(options.fps, 15 | 30 | 60) {
        options.fps
    } else {
        FPS
    };
    if options.gif {
        options.camera = false;
        options.audio = RecordingAudio::Off;
        options.pointer = false;
        fps = fps.min(30);
        let scale = (1280.0 / f64::from(width))
            .min(720.0 / f64::from(height))
            .min(1.0);
        width = ((f64::from(width) * scale).round() as i32 & !1).max(2);
        height = ((f64::from(height) * scale).round() as i32 & !1).max(2);
    }
    let frame_interval = Duration::from_nanos(1_000_000_000 / u64::from(fps));
    let frame_duration = TICKS_PER_SECOND / i64::from(fps);
    let _mf = MediaFoundation::start().map_err(|e| format!("Media Foundation: {e}"))?;
    unsafe {
        // A thread é dedicada. A origem negativa dos monitores é mantida na cópia GDI.
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let target = source;
    let mut source = match source {
        Source::Screen(rect) => {
            if let Some(hdr) = HdrDesktop::new(rect, width, height)? {
                FrameSource::Hdr(Box::new(hdr))
            } else {
                FrameSource::Screen(Desktop::new(rect, width, height)?)
            }
        }
        Source::Window {
            handle, process, ..
        } => FrameSource::Window(Box::new(WindowCapture::new(
            handle, process, width, height,
        )?)),
        #[cfg(test)]
        Source::Fixture(_) => {
            FrameSource::Fixture([35, 155, 75, 255].repeat(width as usize * height as usize))
        }
    };
    let mut writer = if options.gif {
        LiveWriter::Gif(
            GifWriter::new(&output.path, width as usize, height as usize)
                .map_err(|e| format!("Codificador GIF: {e}"))?,
            Vec::new(),
            0,
        )
    } else {
        LiveWriter::Mp4(
            Encoder::with_fps(
                &output.path,
                width,
                height,
                options.audio != RecordingAudio::Off,
                fps,
            )
            .map_err(|e| format!("Codificador MP4: {e}"))?,
        )
    };
    if control.load(Ordering::Acquire) == CANCEL {
        return Err("Gravação cancelada.".into());
    }
    let mut pointer = if options.pointer {
        Some(
            crate::pointer_trace::PointerTrace::new(&output.path)
                .map_err(|e| format!("Dados do cursor: {e}"))?,
        )
    } else {
        None
    };
    let mut camera = if options.camera {
        let mut camera = Camera::open(options.camera_id)?;
        let deadline = Instant::now() + Duration::from_secs(3);
        while camera
            .read()
            .map_err(|error| format!("Câmera: {error}"))?
            .is_none()
        {
            if control.load(Ordering::Acquire) == CANCEL {
                return Err("Gravação cancelada.".into());
            }
            if Instant::now() >= deadline {
                return Err(super::localized(
                    "Nenhum quadro recebido da câmera.",
                    "No video received from the camera.",
                    "Aucune image reçue de la caméra.",
                ));
            }
            thread::park_timeout(Duration::from_millis(8));
        }
        let path = camera_recording::path(&output.path);
        std::fs::create_dir_all(path.parent().unwrap())
            .map_err(|error| format!("Câmera: {error}"))?;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| format!("Câmera: {error}"))?;
        output.camera_path = Some(path.clone());
        let stream =
            Encoder::with_fps(&path, CAMERA_WIDTH as i32, CAMERA_HEIGHT as i32, false, fps)
                .map_err(|error| format!("Câmera: {error}"))?;
        Some((
            camera,
            stream,
            vec![0; CAMERA_WIDTH * CAMERA_HEIGHT * 4],
            false,
        ))
    } else {
        None
    };
    let mut audio = if options.audio == RecordingAudio::Off {
        None
    } else {
        Some(
            AudioMixer::start(options.audio)
                .map_err(|e| format!("Fonte de áudio indisponível: {e}"))?,
        )
    };
    let mut captions = if options.keys {
        crate::shortcut_caption::Caption::new(width as usize, height as usize)
    } else {
        None
    };
    let mut composed = Vec::new();
    let start = Instant::now();
    let mut pause_started = None;
    let mut pause_time = Duration::ZERO;
    let mut samples = 0;
    let mut video_end = 0;
    loop {
        let state = control.load(Ordering::Acquire);
        match state {
            CANCEL => return Err("Gravação cancelada.".into()),
            STOP if samples > 0 => break,
            _ => {}
        }
        if state == RUN && paused.load(Ordering::Acquire) {
            if pause_started.is_none() {
                if let (Some(audio), LiveWriter::Mp4(encoder)) = (&mut audio, &writer) {
                    audio
                        .drain(encoder, video_end, video_end)
                        .map_err(|e| format!("Captura de áudio: {e}"))?;
                    audio.timeline.pending.clear();
                }
                if let Some(captions) = &mut captions {
                    captions.clear();
                }
                pause_started = Some(Instant::now());
            }
            if let Some(audio) = &mut audio {
                audio
                    .discard()
                    .map_err(|e| format!("Captura de áudio: {e}"))?;
            }
            thread::park_timeout(frame_interval);
            continue;
        }
        if let Some(begin) = pause_started.take() {
            let elapsed = begin.elapsed();
            pause_time += elapsed;
            if let Some(audio) = &mut audio {
                audio
                    .discard()
                    .map_err(|e| format!("Captura de áudio: {e}"))?;
                audio.origin += (elapsed.as_nanos() / 100) as i64;
            }
        }
        let frame_start = Instant::now();
        let timestamp = if samples == 0 {
            0
        } else {
            ((start.elapsed().saturating_sub(pause_time)).as_nanos() / 100) as i64
        };
        let mut frame = match &mut source {
            FrameSource::Screen(desktop) => desktop.capture()?,
            FrameSource::Hdr(desktop) => desktop.capture()?,
            #[cfg(test)]
            FrameSource::Fixture(pixels) => pixels,
            FrameSource::Window(window) => match window.capture()? {
                Some(frame) => frame,
                None if samples > 0 => break,
                None => {
                    return Err(super::localized(
                        "A janela selecionada não está mais disponível.",
                        "The selected window is no longer available.",
                        "La fenêtre sélectionnée n’est plus disponible.",
                    ))
                }
            },
        };
        if let Some((camera, stream, pixels, written)) = &mut camera {
            if let Some((sample, layout)) =
                camera.read().map_err(|error| format!("Câmera: {error}"))?
            {
                camera_recording::render_track(pixels, sample, layout);
                stream
                    .write(pixels, timestamp)
                    .map_err(|error| format!("Câmera: {error}"))?;
                *written = true;
            }
        }
        if let Some(captions) = &mut captions {
            composed.clear();
            composed.extend_from_slice(frame);
            captions.draw(
                &mut composed,
                (width as usize, height as usize),
                target,
                timestamp,
            );
            frame = &composed;
        }
        writer
            .write(frame, timestamp)
            .map_err(|e| format!("Quadro da gravação: {e}"))?;
        if let Some(pointer) = &mut pointer {
            pointer
                .record(target, timestamp, (width, height))
                .map_err(|e| format!("Dados do cursor: {e}"))?;
        }
        if samples == 0 {
            let _ = poster.send(make_poster(frame, width, height));
        }
        video_end = timestamp + frame_duration;
        if let (Some(audio), LiveWriter::Mp4(encoder)) = (&mut audio, &writer) {
            audio
                .drain(
                    encoder,
                    video_end,
                    (video_end - TICKS_PER_SECOND / 10).max(0),
                )
                .map_err(|e| format!("Captura de áudio: {e}"))?;
        }
        samples += 1;
        thread::park_timeout(frame_interval.saturating_sub(frame_start.elapsed()));
    }
    if let (Some(mut audio), LiveWriter::Mp4(encoder), None) = (audio, &writer, pause_started) {
        audio
            .drain(encoder, video_end, video_end)
            .map_err(|e| format!("Captura de áudio: {e}"))?;
    }
    if let Some((camera, stream, _, written)) = camera {
        drop(camera);
        if written {
            stream
                .finish()
                .map_err(|error| format!("Câmera: {error}"))?;
        } else {
            drop(stream);
            if let Some(path) = output.camera_path.take() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    writer
        .finish(video_end)
        .map_err(|e| format!("Finalização da gravação: {e}"))?;
    if control.load(Ordering::Acquire) == CANCEL {
        return Err("Gravação cancelada.".into());
    }
    if let Some(pointer) = pointer {
        pointer
            .finish()
            .map_err(|e| format!("Dados do cursor: {e}"))?;
    }
    output.saved = true;
    Ok(())
}

enum LiveWriter {
    Mp4(Encoder),
    Gif(GifWriter, Vec<u8>, i64),
}

impl LiveWriter {
    fn write(
        &mut self,
        frame: &[u8],
        at: i64,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        match self {
            Self::Mp4(encoder) => encoder.write(frame, at)?,
            Self::Gif(writer, last, before) => {
                if !last.is_empty() {
                    writer.write(last, gif_delay(*before, at))?;
                }
                last.clear();
                last.extend_from_slice(frame);
                *before = at;
            }
        }
        Ok(())
    }

    fn finish(self, end: i64) -> std::result::Result<(), Box<dyn std::error::Error>> {
        match self {
            Self::Mp4(encoder) => encoder.finish()?,
            Self::Gif(mut writer, last, before) => {
                if !last.is_empty() {
                    writer.write(&last, gif_delay(before, end))?;
                }
                writer.finish()?;
            }
        }
        Ok(())
    }
}

fn gif_delay(before: i64, after: i64) -> u16 {
    (after / 100_000 - before / 100_000).clamp(1, i64::from(u16::MAX)) as u16
}

enum FrameSource {
    Screen(Desktop),
    Hdr(Box<HdrDesktop>),
    Window(Box<WindowCapture>),
    #[cfg(test)]
    Fixture(Vec<u8>),
}

struct HdrDesktop {
    gdi: Option<Desktop>,
    output: Vec<u8>,
    bounds: RECT,
    screen: RECT,
    monitors: Vec<(crate::hdr_capture::MonitorCapture, RECT, RECT)>,
}

impl HdrDesktop {
    fn new(rect: RECT, width: i32, height: i32) -> Result<Option<Self>, String> {
        use crate::hdr_capture::{displays, intersect, MonitorCapture};
        let mut monitors = Vec::new();
        let scale_x = |x: i32| (i64::from(x - rect.left) * i64::from(width) / i64::from(rect.right - rect.left)) as i32;
        let scale_y = |y: i32| (i64::from(y - rect.top) * i64::from(height) / i64::from(rect.bottom - rect.top)) as i32;
        for display in displays().into_iter().filter(|display| display.white.is_some()) {
            let Some(source) = intersect(rect, display.rect) else { continue };
            let dest = RECT { left: scale_x(source.left), top: scale_y(source.top), right: scale_x(source.right), bottom: scale_y(source.bottom) };
            if dest.left == dest.right || dest.top == dest.bottom { continue; }
            if let Ok(monitor) = MonitorCapture::new(display) {
                monitors.push((monitor, source, dest));
            }
        }
        if monitors.is_empty() { return Ok(None); }
        let bounds = RECT { left: 0, top: 0, right: width, bottom: height };
        let single = monitors.len() == 1 && monitors[0].2 == bounds;
        let gdi = if single { None } else { Some(Desktop::new(rect, width, height)?) };
        let output = if single { Vec::new() } else { vec![0; width as usize * height as usize * 4] };
        Ok(Some(Self { gdi, output, bounds, screen: rect, monitors }))
    }

    fn capture(&mut self) -> Result<&[u8], String> {
        if let Some(gdi) = &mut self.gdi {
            self.output.copy_from_slice(gdi.capture()?);
            self.monitors.retain_mut(|(monitor, source, dest)| {
                let size = ((dest.right - dest.left) as u32, (dest.bottom - dest.top) as u32);
                if let Ok(piece) = monitor.capture(*source, size, true) {
                    crate::hdr_capture::paste(self.bounds, *dest, &mut self.output, piece, true);
                    true
                } else {
                    false
                }
            });
            return Ok(&self.output);
        }
        let (monitor, source, _) = &mut self.monitors[0];
        if let Ok(piece) = monitor.capture(*source, (self.bounds.right as u32, self.bounds.bottom as u32), true) {
            return Ok(piece);
        }
        let (w, h) = (self.bounds.right, self.bounds.bottom);
        self.output.resize(w as usize * h as usize * 4, 0);
        let gdi = self.gdi.insert(Desktop::new(self.screen, w, h)?);
        self.output.copy_from_slice(gdi.capture()?);
        Ok(&self.output)
    }
}

fn make_poster(frame: &[u8], width: i32, height: i32) -> (i32, i32, Vec<u8>) {
    let scale = (320.0 / f64::from(width))
        .min(180.0 / f64::from(height))
        .min(1.0);
    let (w, h) = (
        (f64::from(width) * scale).round() as i32,
        (f64::from(height) * scale).round() as i32,
    );
    let (w, h) = (w.max(1), h.max(1));
    let mut image = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let row = height - 1 - y * height / h;
        for x in 0..w {
            let pixel = ((row * width + x * width / w) * 4) as usize;
            image.extend_from_slice(&frame[pixel..pixel + 3]);
            image.push(255);
        }
    }
    (w, h, image)
}

struct Desktop {
    screen: HDC,
    buffer: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    rect: RECT,
    width: i32,
    height: i32,
}

impl Desktop {
    fn new(rect: RECT, width: i32, height: i32) -> Result<Self, String> {
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() {
                return Err("Não foi possível acessar a tela.".into());
            }
            let mut desktop = Self {
                screen,
                buffer: CreateCompatibleDC(screen),
                bitmap: HBITMAP::default(),
                previous: HGDIOBJ::default(),
                bits: ptr::null_mut(),
                rect,
                width,
                height,
            };
            if desktop.buffer.is_invalid() {
                return Err("Não foi possível preparar a captura da tela.".into());
            }
            let bitmap_info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    // RGB32 usa linhas invertidas por padrão (DIB de baixo para cima).
                    biHeight: height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            desktop.bitmap = CreateDIBSection(
                screen,
                &bitmap_info,
                DIB_RGB_COLORS,
                &mut desktop.bits as *mut _ as *mut _,
                None,
                0,
            )
            .map_err(|e| format!("Buffer da gravação: {e}"))?;
            desktop.previous = SelectObject(desktop.buffer, desktop.bitmap);
            if desktop.previous.is_invalid() || desktop.bits.is_null() {
                return Err("Não foi possível selecionar o buffer da gravação.".into());
            }
            SetStretchBltMode(desktop.buffer, COLORONCOLOR);
            Ok(desktop)
        }
    }

    fn capture(&mut self) -> Result<&[u8], String> {
        let RECT {
            left,
            top,
            right,
            bottom,
        } = self.rect;
        unsafe {
            let copied = if (self.width, self.height) == (right - left, bottom - top) {
                BitBlt(
                    self.buffer,
                    0,
                    0,
                    self.width,
                    self.height,
                    self.screen,
                    left,
                    top,
                    SRCCOPY | CAPTUREBLT,
                )
                .is_ok()
            } else {
                StretchBlt(
                    self.buffer,
                    0,
                    0,
                    self.width,
                    self.height,
                    self.screen,
                    left,
                    top,
                    right - left,
                    bottom - top,
                    SRCCOPY | CAPTUREBLT,
                )
                .as_bool()
            };
            if !copied || !GdiFlush().as_bool() {
                return Err("Não foi possível ler a área de gravação.".into());
            }
            Ok(slice::from_raw_parts(
                self.bits,
                (self.width * self.height * 4) as usize,
            ))
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe {
            if !self.previous.is_invalid() {
                SelectObject(self.buffer, self.previous);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap);
            }
            if !self.buffer.is_invalid() {
                let _ = DeleteDC(self.buffer);
            }
            ReleaseDC(HWND::default(), self.screen);
        }
    }
}

pub(super) struct MediaFoundation;

impl MediaFoundation {
    pub(super) fn start() -> comum::windows::core::Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                CoUninitialize();
                return Err(e);
            }
        }
        Ok(Self)
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

pub(super) struct Encoder {
    writer: IMFSinkWriter,
    stream: u32,
    audio: Option<u32>,
    frame_duration: i64,
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn video_type(
    subtype: &GUID,
    width: i32,
    height: i32,
) -> comum::windows::core::Result<IMFMediaType> {
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        kind.SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | height as u64)?;
        kind.SetUINT64(&MF_MT_FRAME_RATE, ((FPS as u64) << 32) | 1)?;
        kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1)?;
        Ok(kind)
    }
}

impl Encoder {
    #[cfg(test)]
    fn new(
        path: &Path,
        width: i32,
        height: i32,
        audio: bool,
    ) -> comum::windows::core::Result<Self> {
        Self::with_fps(path, width, height, audio, FPS)
    }

    pub(super) fn with_fps(
        path: &Path,
        width: i32,
        height: i32,
        audio: bool,
        fps: u32,
    ) -> comum::windows::core::Result<Self> {
        unsafe {
            let path = wide_path(path);
            let writer = MFCreateSinkWriterFromURL(PCWSTR(path.as_ptr()), None, None)?;
            let mp4 = video_type(&MFVideoFormat_H264, width, height)?;
            mp4.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(fps) << 32) | 1)?;
            mp4.SetUINT32(
                &MF_MT_AVG_BITRATE,
                (width as u32 * height as u32 * 4 * fps / FPS).max(300_000),
            )?;
            let stream = writer.AddStream(&mp4)?;
            let input = video_type(&MFVideoFormat_RGB32, width, height)?;
            input.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(fps) << 32) | 1)?;
            input.SetUINT32(&MF_MT_DEFAULT_STRIDE, (-4 * width) as u32)?;
            writer.SetInputMediaType(stream, &input, None)?;
            let audio = if audio {
                let aac = audio_type(&MFAudioFormat_AAC)?;
                aac.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 16_000)?;
                let stream = writer.AddStream(&aac)?;
                let pcm = audio_type(&MFAudioFormat_PCM)?;
                pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, AUDIO_FRAME_BYTES as u32)?;
                pcm.SetUINT32(
                    &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
                    AUDIO_RATE * AUDIO_FRAME_BYTES as u32,
                )?;
                writer.SetInputMediaType(stream, &pcm, None)?;
                Some(stream)
            } else {
                None
            };
            writer.BeginWriting()?;
            Ok(Self {
                writer,
                stream,
                audio,
                frame_duration: TICKS_PER_SECOND / i64::from(fps),
            })
        }
    }

    pub(super) fn write(
        &mut self,
        data: &[u8],
        timestamp: i64,
    ) -> comum::windows::core::Result<()> {
        self.write_sample(self.stream, data, timestamp, self.frame_duration)
    }

    pub(super) fn write_for(
        &self,
        data: &[u8],
        timestamp: i64,
        duration: i64,
    ) -> comum::windows::core::Result<()> {
        self.write_sample(self.stream, data, timestamp, duration)
    }

    pub(super) fn write_audio(&self, data: &[u8], frame: i64) -> comum::windows::core::Result<()> {
        if let Some(stream) = self.audio {
            let time = |f| f * TICKS_PER_SECOND / i64::from(AUDIO_RATE);
            let end = frame + (data.len() / AUDIO_FRAME_BYTES) as i64;
            self.write_sample(stream, data, time(frame), time(end) - time(frame))?;
        }
        Ok(())
    }

    fn write_sample(
        &self,
        stream: u32,
        data: &[u8],
        timestamp: i64,
        duration: i64,
    ) -> comum::windows::core::Result<()> {
        unsafe {
            let sample = MFCreateSample()?;
            let buffer = MFCreateMemoryBuffer(data.len() as u32)?;
            let mut target = ptr::null_mut();
            buffer.Lock(&mut target, None, None)?;
            ptr::copy_nonoverlapping(data.as_ptr(), target, data.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(data.len() as u32)?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(timestamp)?;
            sample.SetSampleDuration(duration)?;
            self.writer.WriteSample(stream, &sample)
        }
    }

    pub(super) fn finish(self) -> comum::windows::core::Result<()> {
        unsafe { self.writer.Finalize() }
    }
}

pub(super) fn audio_type(subtype: &GUID) -> comum::windows::core::Result<IMFMediaType> {
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, AUDIO_RATE)?;
        kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, u32::from(AUDIO_CHANNELS))?;
        Ok(kind)
    }
}

struct AudioInput {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    next_frame: i64,
}

impl AudioInput {
    fn start(system: bool) -> comum::windows::core::Result<Self> {
        unsafe {
            let endpoints: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let (flow, flags) = if system {
                (eRender, AUDCLNT_STREAMFLAGS_LOOPBACK)
            } else {
                (eCapture, 0)
            };
            let device = endpoints.GetDefaultAudioEndpoint(flow, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = WAVEFORMATEX {
                wFormatTag: 1, // WAVE_FORMAT_PCM
                nChannels: AUDIO_CHANNELS,
                nSamplesPerSec: AUDIO_RATE,
                nAvgBytesPerSec: AUDIO_RATE * AUDIO_FRAME_BYTES as u32,
                nBlockAlign: AUDIO_FRAME_BYTES as u16,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                TICKS_PER_SECOND,
                0,
                &format,
                None,
            )?;
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            Ok(Self {
                client,
                capture,
                next_frame: 0,
            })
        }
    }

    fn drain(
        &mut self,
        origin: i64,
        video_end: i64,
        timeline: &mut MixBuffer,
    ) -> comum::windows::core::Result<()> {
        unsafe {
            while self.capture.GetNextPacketSize()? != 0 {
                let (mut data, mut frames, mut flags, mut timestamp) = (ptr::null_mut(), 0, 0, 0);
                self.capture.GetBuffer(
                    &mut data,
                    &mut frames,
                    &mut flags,
                    None,
                    Some(&mut timestamp),
                )?;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                let bytes = frames as usize * AUDIO_FRAME_BYTES;
                let relative = timestamp as i64 - origin;
                let first = if flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0
                    && relative <= video_end + TICKS_PER_SECOND / 4
                {
                    audio_frames_at(relative)
                } else {
                    timeline.written.max(self.next_frame)
                };
                let skip =
                    (self.next_frame.max(timeline.written) - first).clamp(0, i64::from(frames));
                if !silent && skip < i64::from(frames) {
                    let packet = slice::from_raw_parts(data, bytes);
                    timeline.add(first + skip, &packet[skip as usize * AUDIO_FRAME_BYTES..]);
                }
                self.capture.ReleaseBuffer(frames)?;
                self.next_frame = self.next_frame.max(first + i64::from(frames));
            }
        }
        Ok(())
    }
}

impl Drop for AudioInput {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

fn audio_frames_at(ticks: i64) -> i64 {
    ticks * i64::from(AUDIO_RATE) / TICKS_PER_SECOND
}

#[derive(Default)]
struct MixBuffer {
    // One contiguous part of the shared QPC timeline for both endpoints.
    written: i64,
    pending: VecDeque<[i32; 2]>,
}

impl MixBuffer {
    fn add(&mut self, at: i64, data: &[u8]) {
        let first = (at - self.written).max(0) as usize;
        let count = data.len() / AUDIO_FRAME_BYTES;
        self.pending
            .resize(self.pending.len().max(first + count), [0; 2]);
        for (frame, sample) in self
            .pending
            .iter_mut()
            .skip(first)
            .zip(data.chunks_exact(AUDIO_FRAME_BYTES))
        {
            frame[0] += i32::from(i16::from_le_bytes([sample[0], sample[1]]));
            frame[1] += i32::from(i16::from_le_bytes([sample[2], sample[3]]));
        }
    }

    fn pop(&mut self, count: usize, bytes: &mut Vec<u8>) {
        bytes.clear();
        for _ in 0..count {
            let frame = self.pending.pop_front().unwrap_or([0; 2]);
            for value in frame {
                bytes.extend_from_slice(
                    &(value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16).to_le_bytes(),
                );
            }
        }
        self.written += count as i64;
    }
}

struct AudioMixer {
    inputs: Vec<AudioInput>,
    timeline: MixBuffer,
    origin: i64,
    report: Vec<u8>,
}

impl AudioMixer {
    fn start(source: RecordingAudio) -> comum::windows::core::Result<Self> {
        let mut inputs = Vec::new();
        if matches!(
            source,
            RecordingAudio::Microphone | RecordingAudio::MicrophoneAndSystem
        ) {
            inputs.push(AudioInput::start(false)?);
        }
        if matches!(
            source,
            RecordingAudio::System | RecordingAudio::MicrophoneAndSystem
        ) {
            inputs.push(AudioInput::start(true)?);
        }
        let (mut counter, mut frequency) = (0, 0);
        unsafe {
            QueryPerformanceFrequency(&mut frequency)?;
            QueryPerformanceCounter(&mut counter)?;
        }
        let origin =
            (i128::from(counter) * i128::from(TICKS_PER_SECOND) / i128::from(frequency)) as i64;
        Ok(Self {
            inputs,
            timeline: MixBuffer::default(),
            origin,
            report: Vec::with_capacity(AUDIO_FRAME_BYTES * 4800),
        })
    }

    fn drain(
        &mut self,
        encoder: &Encoder,
        video_end: i64,
        pad_to: i64,
    ) -> comum::windows::core::Result<()> {
        for input in &mut self.inputs {
            input.drain(self.origin, video_end, &mut self.timeline)?;
        }
        let end = audio_frames_at(pad_to);
        while self.timeline.written < end {
            let start = self.timeline.written;
            self.timeline
                .pop((end - start).min(4800) as usize, &mut self.report);
            encoder.write_audio(&self.report, start)?;
        }
        Ok(())
    }

    fn discard(&mut self) -> comum::windows::core::Result<()> {
        for input in &mut self.inputs {
            unsafe {
                while input.capture.GetNextPacketSize()? != 0 {
                    let (mut data, mut frames, mut flags) = (ptr::null_mut(), 0, 0);
                    input
                        .capture
                        .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                    input.capture.ReleaseBuffer(frames)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires Windows Media Foundation codecs but uses generated pixels only"]
    fn pause_omits_wall_clock_pause_from_recording_timestamps() {
        let path =
            std::env::temp_dir().join(format!("wacos-pause-fixture-{}.mp4", std::process::id()));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let rect = RECT {
            left: 0,
            top: 0,
            right: 320,
            bottom: 240,
        };
        let mut recording =
            Recording::start_with_options(Source::Fixture(rect), path.clone(), Options::default())
                .unwrap();
        assert!(recording
            .poster
            .recv_timeout(Duration::from_secs(3))
            .is_ok());
        std::thread::sleep(Duration::from_millis(145));
        recording.pause(true);
        std::thread::sleep(Duration::from_millis(700));
        recording.pause(false);
        std::thread::sleep(Duration::from_millis(145));
        recording.stop();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = recording.result() {
                result.unwrap();
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let _mf = MediaFoundation::start().unwrap();
        let duration = unsafe {
            let reader =
                MFCreateSourceReaderFromURL(PCWSTR(wide_path(&path).as_ptr()), None).unwrap();
            let length = reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .unwrap();
            u64::try_from(&length).unwrap()
        };
        std::fs::remove_file(path).unwrap();
        assert!(
            (1_900_000..6_500_000).contains(&duration),
            "paused duration was written into the MP4: {duration}"
        );
    }

    #[test]
    #[ignore = "requires Windows Imaging Component; source is generated pixels only"]
    fn direct_gif_recording_writes_multiple_frames_at_the_selected_rate() {
        let path =
            std::env::temp_dir().join(format!("wacos-live-gif-fixture-{}.gif", std::process::id()));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let rect = RECT {
            left: 0,
            top: 0,
            right: 320,
            bottom: 240,
        };
        let mut recording = Recording::start_with_options(
            Source::Fixture(rect),
            path.clone(),
            Options {
                gif: true,
                fps: 15,
                ..Options::default()
            },
        )
        .unwrap();
        assert!(recording
            .poster
            .recv_timeout(Duration::from_secs(3))
            .is_ok());
        std::thread::sleep(Duration::from_millis(230));
        recording.stop();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = recording.result() {
                result.unwrap();
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let _mf = MediaFoundation::start().unwrap();
        let count = unsafe {
            use comum::windows::Win32::Graphics::Imaging::*;
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_ALL).unwrap();
            let decoder = wic
                .CreateDecoderFromFilename(
                    PCWSTR(wide_path(&path).as_ptr()),
                    None,
                    comum::windows::Win32::Foundation::GENERIC_READ,
                    WICDecodeMetadataCacheOnLoad,
                )
                .unwrap();
            decoder.GetFrameCount().unwrap()
        };
        std::fs::remove_file(path).unwrap();
        assert!(
            (3..=5).contains(&count),
            "expected approximately four frames at 15 fps, got {count}"
        );
    }

    #[test]
    fn windows_audio_endpoints_mix_at_shared_timestamps_without_wrapping() {
        let mut mix = MixBuffer::default();
        let stereo = |l: i16, r: i16| [l.to_le_bytes(), r.to_le_bytes()].concat();
        mix.add(1, &[stereo(20000, -20000), stereo(1000, -1000)].concat());
        mix.add(2, &[stereo(30000, -32000), stereo(1500, -1500)].concat());
        let mut output = Vec::new();
        mix.pop(5, &mut output);
        assert_eq!(
            output,
            [
                stereo(0, 0),
                stereo(20000, -20000),
                stereo(31000, i16::MIN),
                stereo(1500, -1500),
                stereo(0, 0)
            ]
            .concat()
        );
    }

    #[test]
    fn recording_dimensions_fit_encoder_and_preserve_aspect_ratio() {
        use RecordingQuality::*;
        assert_eq!(output_dimensions(3840, 2160, Efficient), Some((1920, 1080)));
        assert_eq!(output_dimensions(2160, 3840, Efficient), Some((1080, 1920)));
        assert_eq!(output_dimensions(3840, 2160, Original), Some((3840, 2160)));
        assert_eq!(output_dimensions(2160, 3840, Original), Some((2160, 3840)));
        assert_eq!(output_dimensions(6000, 4000, Original), Some((3240, 2160)));
        assert_eq!(output_dimensions(321, 241, Original), Some((320, 240)));
        assert_eq!(output_dimensions(0, 100, Efficient), None);
    }

    #[test]
    fn preview_converts_bottom_up_dib_to_opaque_top_down_bgra() {
        let frame = [15, 16, 17, 0, 40, 41, 42, 0];
        let (w, h, image) = make_poster(&frame, 1, 2);
        assert_eq!((w, h), (1, 2));
        assert_eq!(image, [40, 41, 42, 255, 15, 16, 17, 255]);
    }

    #[test]
    fn empty_region_reports_error_and_cleans_up_reserved_output() {
        let path =
            std::env::temp_dir().join(format!("wacos-empty-recording-{}.mp4", std::process::id()));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let output = Output::new(path.clone());
        let (poster, _) = mpsc::channel();
        assert!(run(
            Source::Screen(RECT::default()),
            output,
            Options::default(),
            &AtomicU8::new(RUN),
            &AtomicBool::new(false),
            poster
        )
        .is_err());
        assert!(!path.exists());
    }

    #[test]
    #[ignore = "requires Windows Media Foundation H.264 encoder and decoder"]
    fn synthetic_original_resolution_keeps_dimensions_and_wall_clock() {
        let _mf = MediaFoundation::start().unwrap();
        for (width, height) in [(3840, 2160), (2160, 3840)] {
            let path = std::env::temp_dir().join(format!(
                "wacos-synthetic-{width}x{height}-{}.mp4",
                std::process::id()
            ));
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            let mut output = Output::new(path);
            let start = Instant::now();
            let mut writer = Encoder::new(&output.path, width, height, false).unwrap();
            let stride = width as usize * 4;
            let mut frame = vec![0u8; stride * height as usize];
            for (y, row) in frame.chunks_exact_mut(stride).enumerate() {
                for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                    pixel.copy_from_slice(&[(x / 8) as u8, (y / 8) as u8, 80, 255]);
                }
            }
            for i in 0..12 {
                frame[i * stride..(i + 1) * stride].fill(i as u8 * 8);
                let timestamp = i as i64 * FRAME_DURATION + if i >= 6 { 500_000 } else { 0 };
                writer.write(&frame, timestamp).unwrap();
            }
            writer.finish().unwrap();
            println!(
                "{width}×{height} encoded 12 frames in {:?}",
                start.elapsed()
            );
            unsafe {
                let path = wide_path(&output.path);
                let reader = MFCreateSourceReaderFromURL(PCWSTR(path.as_ptr()), None).unwrap();
                let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
                let nv12 = video_type(&MFVideoFormat_NV12, width, height).unwrap();
                reader.SetCurrentMediaType(stream, None, &nv12).unwrap();
                let mut count = 0;
                let mut last_time = 0;
                loop {
                    let (mut flags, mut timestamp, mut sample) = (0, 0, None);
                    reader
                        .ReadSample(
                            stream,
                            0,
                            None,
                            Some(&mut flags),
                            Some(&mut timestamp),
                            Some(&mut sample),
                        )
                        .unwrap();
                    if let Some(sample) = sample {
                        assert!(
                            sample.GetTotalLength().unwrap() >= (width * height * 3 / 2) as u32
                        );
                        count += 1;
                        last_time = timestamp;
                    }
                    if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                        break;
                    }
                }
                let media_type = reader.GetCurrentMediaType(stream).unwrap();
                assert_eq!(
                    media_type.GetUINT64(&MF_MT_FRAME_SIZE).unwrap(),
                    (width as u64) << 32 | height as u64
                );
                // O conversor pode repetir um quadro no intervalo sem amostra.
                assert!((12..=14).contains(&count), "decoded {count} video frames");
                assert!(
                    (last_time - 11 * FRAME_DURATION - 500_000).abs() <= FRAME_DURATION,
                    "last sample at {last_time} (100 ns units)"
                );
            }
            if std::env::var_os("WACOS_KEEP_SYNTHETIC_MP4").is_some() {
                output.saved = true;
                println!("{}", output.path.display());
            }
        }
    }

    #[test]
    #[ignore = "requires Windows Media Foundation H.264 encoder and decoder"]
    fn synthetic_mp4_decodes() {
        let path = std::env::temp_dir().join(format!(
            "wacos-synthetic-recording-{}.mp4",
            std::process::id()
        ));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let mut output = Output::new(path);
        let _mf = MediaFoundation::start().unwrap();
        let mut writer = Encoder::new(&output.path, 320, 240, true).unwrap();
        for i in 0..FPS {
            let data: Vec<_> = (0..320 * 240)
                .flat_map(|p| [p as u8, (p / 320) as u8, i as u8 * 8, 255])
                .collect();
            writer.write(&data, i64::from(i) * FRAME_DURATION).unwrap();
            let frames = AUDIO_RATE / FPS;
            let first = i * frames;
            let tone: Vec<_> = (first..first + frames)
                .flat_map(|frame| {
                    let phase =
                        f64::from(frame) * std::f64::consts::TAU * 440.0 / f64::from(AUDIO_RATE);
                    let data = ((phase.sin() * 6000.0) as i16).to_le_bytes();
                    [data[0], data[1], data[0], data[1]]
                })
                .collect();
            writer.write_audio(&tone, i64::from(first)).unwrap();
        }
        writer.finish().unwrap();
        assert!(std::fs::metadata(&output.path).unwrap().len() > 1024);
        unsafe {
            let path = wide_path(&output.path);
            let reader = MFCreateSourceReaderFromURL(PCWSTR(path.as_ptr()), None).unwrap();
            let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            let rgb = video_type(&MFVideoFormat_NV12, 320, 240).unwrap();
            reader.SetCurrentMediaType(stream, None, &rgb).unwrap();
            let mut decoded = 0;
            let mut last_time = 0;
            loop {
                let mut flags = 0;
                let mut sample = None;
                let mut time = 0;
                reader
                    .ReadSample(
                        stream,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut time),
                        Some(&mut sample),
                    )
                    .unwrap();
                if let Some(sample) = sample {
                    assert!(sample.GetTotalLength().unwrap() >= 320 * 240 * 3 / 2);
                    if decoded == 0 {
                        let buffer = sample.ConvertToContiguousBuffer().unwrap();
                        let mut pixels = ptr::null_mut();
                        buffer.Lock(&mut pixels, None, None).unwrap();
                        let top = *pixels.add(160 + 320 * 8);
                        let bottom = *pixels.add(160 + 320 * 231);
                        buffer.Unlock().unwrap();
                        assert!(top > bottom + 80, "orientation: top={top} bottom={bottom}");
                    }
                    last_time = time;
                    decoded += 1;
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
            }
            assert_eq!(decoded, FPS);
            assert!((9_500_000..10_100_000).contains(&last_time));
            let reader = MFCreateSourceReaderFromURL(PCWSTR(path.as_ptr()), None).unwrap();
            let stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
            let pcm = audio_type(&MFAudioFormat_PCM).unwrap();
            reader.SetCurrentMediaType(stream, None, &pcm).unwrap();
            let mut heard_tone = false;
            let mut audio_frames = 0;
            loop {
                let (mut flags, mut sample) = (0, None);
                reader
                    .ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample))
                    .unwrap();
                if let Some(sample) = sample {
                    let buffer = sample.ConvertToContiguousBuffer().unwrap();
                    let (mut data, mut bytes) = (ptr::null_mut(), 0);
                    buffer.Lock(&mut data, None, Some(&mut bytes)).unwrap();
                    let data = slice::from_raw_parts(data, bytes as usize);
                    heard_tone |= data
                        .chunks_exact(2)
                        .any(|p| i16::from_le_bytes([p[0], p[1]]).unsigned_abs() > 2000);
                    buffer.Unlock().unwrap();
                    audio_frames += bytes as usize / AUDIO_FRAME_BYTES;
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
            }
            assert!(heard_tone);
            assert!(
                (46_000..=50_500).contains(&audio_frames),
                "decoded audio frames: {audio_frames}"
            );
        }
        if std::env::var_os("WACOS_KEEP_SYNTHETIC_MP4").is_some() {
            output.saved = true;
            println!("{}", output.path.display());
        }
    }
}
