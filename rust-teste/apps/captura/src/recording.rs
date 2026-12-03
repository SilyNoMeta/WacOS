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
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use std::{ptr, slice};

const FPS: u32 = 30;
const FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / FPS as u64);
const FRAME_DURATION: i64 = 10_000_000 / FPS as i64; // unidades de 100 ns
const RUN: u8 = 0;
const STOP: u8 = 1;
const CANCEL: u8 = 2;
const TICKS_PER_SECOND: i64 = 10_000_000;
const AUDIO_RATE: u32 = 48_000;
const AUDIO_CHANNELS: u16 = 2;
const AUDIO_FRAME_BYTES: usize = AUDIO_CHANNELS as usize * 2;
static SILENCE: [u8; AUDIO_FRAME_BYTES * 4_800] = [0; AUDIO_FRAME_BYTES * 4_800];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum RecordingAudio {
    #[default]
    Off,
    Microphone,
    System,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum RecordingQuality {
    #[default]
    Efficient,
    Original,
}

pub struct Recording {
    control: Arc<AtomicU8>,
    thread: JoinHandle<()>,
    finished: mpsc::Receiver<Result<(), String>>,
    poster: mpsc::Receiver<(i32, i32, Vec<u8>)>,
    result_delivered: bool,
}

impl Recording {
    /// O caminho pertence a esta gravação. Os limites são pixels físicos e podem ter origem negativa.
    pub fn start_with_options(
        rect: RECT,
        path: PathBuf,
        audio: RecordingAudio,
        quality: RecordingQuality,
    ) -> Result<Self, String> {
        let control = Arc::new(AtomicU8::new(RUN));
        let worker_control = Arc::clone(&control);
        let (sender, finished) = mpsc::channel();
        let (poster_sender, poster) = mpsc::channel();
        let output = Output::new(path);
        let thread = thread::Builder::new()
            .name("wacos-recording".into())
            .spawn(move || {
                let result = run(rect, output, audio, quality, &worker_control, poster_sender);
                let _ = sender.send(result);
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            control,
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
}

impl Output {
    fn new(path: PathBuf) -> Self {
        Self { path, saved: false }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if !self.saved {
            let _ = std::fs::remove_file(&self.path);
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
    rect: RECT,
    mut output: Output,
    audio: RecordingAudio,
    quality: RecordingQuality,
    control: &AtomicU8,
    poster: mpsc::Sender<(i32, i32, Vec<u8>)>,
) -> Result<(), String> {
    if control.load(Ordering::Acquire) == CANCEL {
        return Err("Gravação cancelada.".into());
    }
    let (width, height) =
        output_dimensions(rect.right - rect.left, rect.bottom - rect.top, quality)
            .ok_or("A área de gravação está vazia.")?;
    let _mf = MediaFoundation::start().map_err(|e| format!("Media Foundation: {e}"))?;
    unsafe {
        // A thread é dedicada. A origem negativa dos monitores é mantida na cópia GDI.
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut desktop = Desktop::new(rect, width, height)?;
    let mut writer = Encoder::new(&output.path, width, height, audio != RecordingAudio::Off)
        .map_err(|e| format!("Codificador MP4: {e}"))?;
    if control.load(Ordering::Acquire) == CANCEL {
        return Err("Gravação cancelada.".into());
    }
    let mut audio = if audio == RecordingAudio::Off {
        None
    } else {
        Some(AudioCapture::start(audio).map_err(|e| format!("Fonte de áudio indisponível: {e}"))?)
    };
    let start = Instant::now();
    let mut samples = 0;
    let mut video_end = 0;
    loop {
        match control.load(Ordering::Acquire) {
            CANCEL => return Err("Gravação cancelada.".into()),
            STOP if samples > 0 => break,
            _ => {}
        }
        let frame_start = Instant::now();
        let timestamp = if samples == 0 {
            0
        } else {
            (start.elapsed().as_nanos() / 100) as i64
        };
        let frame = desktop.capture()?;
        writer
            .write(frame, timestamp)
            .map_err(|e| format!("Quadro MP4: {e}"))?;
        if samples == 0 {
            let _ = poster.send(make_poster(frame, width, height));
        }
        video_end = timestamp + FRAME_DURATION;
        if let Some(audio) = &mut audio {
            audio
                .drain(
                    &mut writer,
                    video_end,
                    (video_end - TICKS_PER_SECOND / 10).max(0),
                )
                .map_err(|e| format!("Captura de áudio: {e}"))?;
        }
        samples += 1;
        thread::park_timeout(FRAME_INTERVAL.saturating_sub(frame_start.elapsed()));
    }
    if let Some(mut audio) = audio {
        audio
            .drain(&mut writer, video_end, video_end)
            .map_err(|e| format!("Captura de áudio: {e}"))?;
    }
    writer
        .finish()
        .map_err(|e| format!("Finalização MP4: {e}"))?;
    if control.load(Ordering::Acquire) == CANCEL {
        return Err("Gravação cancelada.".into());
    }
    output.saved = true;
    Ok(())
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

struct MediaFoundation;

impl MediaFoundation {
    fn start() -> comum::windows::core::Result<Self> {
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

struct Encoder {
    writer: IMFSinkWriter,
    stream: u32,
    audio: Option<u32>,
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
    fn new(
        path: &Path,
        width: i32,
        height: i32,
        audio: bool,
    ) -> comum::windows::core::Result<Self> {
        unsafe {
            let path = wide_path(path);
            let writer = MFCreateSinkWriterFromURL(PCWSTR(path.as_ptr()), None, None)?;
            let mp4 = video_type(&MFVideoFormat_H264, width, height)?;
            mp4.SetUINT32(
                &MF_MT_AVG_BITRATE,
                (width as u32 * height as u32 * 4).max(300_000),
            )?;
            let stream = writer.AddStream(&mp4)?;
            let input = video_type(&MFVideoFormat_RGB32, width, height)?;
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
            })
        }
    }

    fn write(&mut self, data: &[u8], timestamp: i64) -> comum::windows::core::Result<()> {
        self.write_sample(self.stream, data, timestamp, FRAME_DURATION)
    }

    fn write_audio(&self, data: &[u8], frame: i64) -> comum::windows::core::Result<()> {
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

    fn finish(self) -> comum::windows::core::Result<()> {
        unsafe { self.writer.Finalize() }
    }
}

fn audio_type(subtype: &GUID) -> comum::windows::core::Result<IMFMediaType> {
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

struct AudioCapture {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    origin: i64,
    frames_written: i64,
    packet: Vec<u8>,
}

impl AudioCapture {
    fn start(source: RecordingAudio) -> comum::windows::core::Result<Self> {
        unsafe {
            let endpoints: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let (flow, flags) = if source == RecordingAudio::System {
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
            let (mut counter, mut frequency) = (0, 0);
            QueryPerformanceFrequency(&mut frequency)?;
            client.Start()?;
            QueryPerformanceCounter(&mut counter)?;
            let origin =
                (i128::from(counter) * i128::from(TICKS_PER_SECOND) / i128::from(frequency)) as i64;
            Ok(Self {
                client,
                capture,
                origin,
                frames_written: 0,
                packet: Vec::new(),
            })
        }
    }

    fn drain(
        &mut self,
        encoder: &mut Encoder,
        video_end: i64,
        pad_to: i64,
    ) -> comum::windows::core::Result<()> {
        let frames_at = |ticks| ticks * i64::from(AUDIO_RATE) / TICKS_PER_SECOND;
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
                self.packet.clear();
                if silent {
                    self.packet.resize(bytes, 0);
                } else {
                    self.packet
                        .extend_from_slice(slice::from_raw_parts(data, bytes));
                }
                self.capture.ReleaseBuffer(frames)?;
                let relative = timestamp as i64 - self.origin;
                let first = if flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0
                    && relative <= video_end + TICKS_PER_SECOND / 4
                {
                    frames_at(relative)
                } else {
                    self.frames_written
                };
                self.pad(encoder, first)?;
                let skip = (self.frames_written - first).clamp(0, i64::from(frames));
                if skip < i64::from(frames) {
                    encoder.write_audio(
                        &self.packet[skip as usize * AUDIO_FRAME_BYTES..],
                        self.frames_written,
                    )?;
                    self.frames_written += i64::from(frames) - skip;
                }
            }
        }
        // A captura do som do sistema não entrega pacotes durante trechos silenciosos.
        self.pad(encoder, frames_at(pad_to))
    }

    fn pad(&mut self, encoder: &Encoder, end: i64) -> comum::windows::core::Result<()> {
        while self.frames_written < end {
            let count = (end - self.frames_written).min((SILENCE.len() / AUDIO_FRAME_BYTES) as i64);
            encoder.write_audio(
                &SILENCE[..count as usize * AUDIO_FRAME_BYTES],
                self.frames_written,
            )?;
            self.frames_written += count;
        }
        Ok(())
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            RECT::default(),
            output,
            RecordingAudio::Off,
            RecordingQuality::Efficient,
            &AtomicU8::new(RUN),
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
