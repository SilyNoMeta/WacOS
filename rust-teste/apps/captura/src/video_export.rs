use crate::pointer_trace::{Pointer, Track};
use crate::recording::camera_recording::{self, Appearance};
use crate::recording::{audio_type, Encoder, MediaFoundation, AUDIO_FRAME_BYTES, AUDIO_RATE};
use crate::video_timeline::{Segment, Span, Timeline, TICKS};
use comum::windows::core::{Error, IUnknown, Interface, PROPVARIANT};
use comum::windows::Win32::Foundation::{E_FAIL, GENERIC_WRITE, HANDLE};
use comum::windows::Win32::Graphics::Imaging::*;
use comum::windows::Win32::Media::MediaFoundation::*;
use comum::windows::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
};
use comum::windows::Win32::System::Com::StructuredStorage::InitPropVariantFromBuffer;
use comum::windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use comum::{pc, wz};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Format {
    Mp4,
    Gif,
}

impl Format {
    pub(super) fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Gif => "gif",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Aspect {
    Source,
    Wide,
    Square,
    Portrait,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum CursorStyle {
    Hidden,
    Arrow,
    LargeArrow,
    BlueClicks,
    OrangeClicks,
    GreenClicks,
    LargeBlueClicks,
    OrangePulse,
}

#[derive(Clone, Copy)]
pub(super) struct Settings {
    pub start: f64,
    pub end: f64,
    pub fps: u32,
    pub max_height: u32,
    pub aspect: Aspect,
    pub background: [u8; 3],
    pub background_alt: Option<[u8; 3]>,
    pub padding: f64,
    pub zoom: f64,
    pub focus: (f64, f64),
    pub cursor: CursorStyle,
    pub automatic_zoom: bool,
    pub ramp_zoom: bool,
    pub camera: Option<Appearance>,
    pub motion: u8,
    pub format: Format,
}

fn reader(path: &Path) -> comum::windows::core::Result<IMFSourceReader> {
    unsafe {
        let mut settings = None;
        MFCreateAttributes(&mut settings, 1)?;
        let settings = settings.ok_or_else(|| Error::from(E_FAIL))?;
        settings.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        MFCreateSourceReaderFromURL(pc(&wz(&path.to_string_lossy())), &settings)
    }
}

fn duration(reader: &IMFSourceReader) -> Result<i64> {
    let value = unsafe {
        reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)?
    };
    Ok(u64::try_from(&value)? as i64)
}

pub(super) fn media_duration(path: &Path) -> Option<u64> {
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_LITE).ok()?;
    }
    let duration = reader(path).ok().and_then(|reader| duration(&reader).ok());
    unsafe {
        let _ = MFShutdown();
    }
    duration
        .filter(|ticks| *ticks >= 0)
        .map(|ticks| (ticks as u64 + TICKS as u64 / 2) / TICKS as u64)
}

fn seek(reader: &IMFSourceReader, at: i64) -> Result<()> {
    unsafe { reader.SetCurrentPosition(&Default::default(), &PROPVARIANT::from(at))? };
    Ok(())
}

struct Sample {
    time: i64,
    bytes: Vec<u8>,
    stride: Option<i32>,
}

fn next_sample(
    reader: &IMFSourceReader,
    stream: u32,
    layout: Option<&FrameLayout>,
) -> Result<Option<Sample>> {
    loop {
        let (mut flags, mut timestamp, mut sample) = (0, 0, None);
        unsafe {
            reader.ReadSample(
                stream,
                0,
                None,
                Some(&mut flags),
                Some(&mut timestamp),
                Some(&mut sample),
            )?;
            if let Some(sample) = sample {
                let buffer = sample.ConvertToContiguousBuffer()?;
                if let Some(layout) = layout {
                    if let Ok(two_d) = buffer.cast::<IMF2DBuffer>() {
                        let (mut scanline, mut stride) = (std::ptr::null_mut(), 0);
                        two_d.Lock2D(&mut scanline, &mut stride)?;
                        let row = layout.width * 4;
                        if scanline.is_null() || (stride.unsigned_abs() as usize) < row {
                            two_d.Unlock2D()?;
                            return Err("Invalid decoded video stride".into());
                        }
                        let mut bytes = vec![0; row * layout.height];
                        for (y, dest) in bytes.chunks_exact_mut(row).enumerate() {
                            let line = scanline.offset(y as isize * stride as isize);
                            dest.copy_from_slice(std::slice::from_raw_parts(line, row));
                        }
                        two_d.Unlock2D()?;
                        return Ok(Some(Sample {
                            time: timestamp,
                            bytes,
                            stride: Some(row as i32),
                        }));
                    }
                }
                let (mut data, mut len) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut data, None, Some(&mut len))?;
                let bytes = std::slice::from_raw_parts(data, len as usize).to_vec();
                buffer.Unlock()?;
                return Ok(Some(Sample {
                    time: timestamp,
                    bytes,
                    stride: None,
                }));
            }
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return Ok(None);
        }
    }
}

struct FrameLayout {
    width: usize,
    height: usize,
    stride: i32,
}

fn video_layout(reader: &IMFSourceReader) -> Result<FrameLayout> {
    unsafe {
        let rgb = MFCreateMediaType()?;
        rgb.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        rgb.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(VIDEO, None, &rgb)?;
        let _ = reader.SetStreamSelection(AUDIO, false);
        let kind = reader.GetCurrentMediaType(VIDEO)?;
        let size = kind.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (width, height) = ((size >> 32) as usize, (size as u32) as usize);
        let stride = kind
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map(|stride| stride as i32)
            .unwrap_or(-(width as i32 * 4));
        if width == 0 || height == 0 {
            return Err("Invalid video dimensions".into());
        }
        Ok(FrameLayout {
            width,
            height,
            stride,
        })
    }
}

pub(super) struct Poster {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

pub(super) enum TimelineMedia {
    Filmstrip(Vec<Poster>),
    Waveform(Vec<f32>),
}

pub(super) fn timeline_media(
    path: &Path,
    result: Sender<TimelineMedia>,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<()> {
    use std::sync::atomic::Ordering;

    let _mf = MediaFoundation::start()?;
    let mut video = VideoFrames::open(path)?;
    let length = duration(&video.reader)?;
    if length <= 0 {
        return Ok(());
    }

    let mut thumbnails = Vec::new();
    const FRAMES: i64 = 10;
    for frame in 0..FRAMES {
        if cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        let time = (length / (2 * FRAMES)) * (2 * frame + 1);
        let Some((sample, layout)) = video.at(time)? else {
            break;
        };
        let width = 112;
        let height = (width * layout.height / layout.width).clamp(1, 84);
        let signed = sample.stride.unwrap_or(layout.stride);
        let stride = signed.unsigned_abs() as usize;
        if stride < layout.width * 4 || sample.bytes.len() < stride * layout.height {
            return Err("Invalid decoded video frame".into());
        }
        let mut pixels = vec![0; width * height * 4];
        for y in 0..height {
            let from_y = y * layout.height / height;
            for x in 0..width {
                let from_x = x * layout.width / width;
                let source_y = if signed < 0 {
                    layout.height - 1 - from_y
                } else {
                    from_y
                };
                let source = source_y * stride + from_x * 4;
                let target = ((height - 1 - y) * width + x) * 4;
                pixels[target..target + 4].copy_from_slice(&sample.bytes[source..source + 4]);
            }
        }
        thumbnails.push(Poster {
            width,
            height,
            pixels,
        });
    }
    drop(video);
    if result.send(TimelineMedia::Filmstrip(thumbnails)).is_err() {
        return Ok(());
    }

    let Some(audio) = AudioTrack::open(path, 0)? else {
        return Ok(());
    };
    let mut peaks = vec![0.0f32; 640];
    while !cancelled.load(Ordering::Acquire) {
        let Some(sample) = next_sample(&audio.reader, AUDIO, None)? else {
            break;
        };
        if sample.time >= length {
            break;
        }
        // Keep the peak of each small PCM block before grouping it by media time.
        for (block, bytes) in sample.bytes.chunks(AUDIO_FRAME_BYTES * 64).enumerate() {
            let time = (sample.time + (block as i64 * 64 * TICKS / i64::from(AUDIO_RATE))).max(0);
            let bin = ((time as f64 / length as f64) * peaks.len() as f64) as usize;
            if let Some(peak) = peaks.get_mut(bin) {
                for sample in bytes.chunks_exact(2) {
                    let amplitude = i16::from_le_bytes([sample[0], sample[1]]).unsigned_abs();
                    *peak = peak.max(f32::from(amplitude) / 32768.0);
                }
            }
        }
    }
    if !cancelled.load(Ordering::Acquire) {
        let _ = result.send(TimelineMedia::Waveform(peaks));
    }
    Ok(())
}

struct VideoFrames {
    reader: IMFSourceReader,
    input: FrameLayout,
    current: Option<Sample>,
    next: Option<Sample>,
}

impl VideoFrames {
    fn open(path: &Path) -> Result<Self> {
        let reader = reader(path)?;
        let input = video_layout(&reader)?;
        Ok(Self {
            reader,
            input,
            current: None,
            next: None,
        })
    }

    fn at(&mut self, time: i64) -> Result<Option<(&Sample, &FrameLayout)>> {
        if self
            .current
            .as_ref()
            .is_none_or(|frame| frame.time > time || time - frame.time > 2 * TICKS)
        {
            seek(&self.reader, time)?;
            self.current = next_sample(&self.reader, VIDEO, Some(&self.input))?;
            self.next = next_sample(&self.reader, VIDEO, Some(&self.input))?;
        }
        while self.next.as_ref().is_some_and(|frame| frame.time <= time) {
            self.current = self.next.take();
            self.next = next_sample(&self.reader, VIDEO, Some(&self.input))?;
        }
        Ok(self.current.as_ref().map(|frame| (frame, &self.input)))
    }
}

#[derive(Default)]
struct MotionPreview {
    previous: Vec<u8>,
    at: Option<i64>,
    size: (usize, usize),
}

impl MotionPreview {
    fn apply(&mut self, frame: &mut [u8], time: i64, size: (usize, usize), strength: u8) {
        if strength == 0 {
            self.at = None;
            return;
        }
        let nearby = self.at.is_some_and(|t| time > t && time - t < TICKS / 4);
        if self.size == size && nearby && self.previous.len() == frame.len() {
            for (prev, px) in self.previous.iter_mut().zip(frame.iter_mut()) {
                let f = *px;
                let p = *prev;
                *prev = f;
                *px = ((u16::from(f) * u16::from(100 - strength)
                    + u16::from(p) * u16::from(strength))
                    / 100) as u8;
            }
        } else {
            self.previous.clear();
            self.previous.extend_from_slice(frame);
        }
        self.size = size;
        self.at = Some(time);
    }
}

fn camera_frames(path: &Path) -> Option<VideoFrames> {
    let path = camera_recording::path(path);
    VideoFrames::open(&path).ok()
}

fn composite_movie(
    frame: &mut [u8],
    size: (usize, usize),
    at: i64,
    sample: (&Sample, &FrameLayout),
    camera: Option<&mut VideoFrames>,
    mut cfg: Settings,
    pointer: Pointer,
    motion: &mut MotionPreview,
) -> Result<()> {
    let (sample, input) = sample;
    if cfg.ramp_zoom {
        let time = at as f64 / TICKS as f64;
        let duration = (cfg.end - cfg.start).max(0.0);
        let ramp = (duration / 3.0).clamp(0.08, 0.5);
        let blend = ((time - cfg.start) / ramp)
            .min((cfg.end - time) / ramp)
            .clamp(0.0, 1.0);
        cfg.zoom = 1.0 + (cfg.zoom - 1.0) * blend * blend * (3.0 - 2.0 * blend);
    }
    composite(sample, input, frame, size, cfg, pointer)?;
    if let Some((track, appearance)) = camera.zip(cfg.camera) {
        if let Some((camera, layout)) = track.at(at)? {
            if camera.time <= at && at - camera.time < TICKS / 2 {
                camera_recording::paint_overlay(
                    frame,
                    size,
                    &camera.bytes,
                    (
                        layout.width,
                        layout.height,
                        camera.stride.unwrap_or(layout.stride),
                    ),
                    appearance,
                );
            }
        }
    }
    motion.apply(frame, at, size, cfg.motion.min(50));
    Ok(())
}

pub(super) fn preview_frames(
    path: &Path,
    requests: Receiver<(f64, Settings)>,
    result: Sender<Poster>,
) -> Result<()> {
    let _mf = MediaFoundation::start()?;
    let mut video = VideoFrames::open(path)?;
    let mut camera = camera_frames(path);
    let length = duration(&video.reader)?;
    let pointer = Track::load(path);
    let mut motion = MotionPreview::default();
    while let Ok(first) = requests.recv() {
        let (at, mut settings) = requests.try_iter().last().unwrap_or(first);
        let at = ((at * TICKS as f64) as i64).clamp(0, length.saturating_sub(1));
        settings.max_height = settings.max_height.min(540);
        let Some(sample) = video.at(at)? else {
            continue;
        };
        let (width, height) = output_size(sample.1, settings);
        let mut pixels = vec![0; width * height * 4];
        composite_movie(
            &mut pixels,
            (width, height),
            at,
            sample,
            camera.as_mut(),
            settings,
            pointer.at(at),
            &mut motion,
        )?;
        if result
            .send(Poster {
                width,
                height,
                pixels,
            })
            .is_err()
        {
            break;
        }
    }
    Ok(())
}

fn output_size(input: &FrameLayout, settings: Settings) -> (usize, usize) {
    let ratio = match settings.aspect {
        Aspect::Source => input.width as f64 / input.height as f64,
        Aspect::Wide => 16.0 / 9.0,
        Aspect::Square => 1.0,
        Aspect::Portrait => 9.0 / 16.0,
    };
    let max = f64::from(settings.max_height);
    let height = (input.height as f64).min(max).min(3840.0 / ratio).max(2.0);
    let even = |n: f64| ((n.floor() as usize) & !1).max(2);
    (even(height * ratio), even(height))
}

fn composite(
    sample: &Sample,
    input: &FrameLayout,
    frame: &mut [u8],
    (width, height): (usize, usize),
    mut cfg: Settings,
    pointer: Pointer,
) -> Result<()> {
    let signed = sample.stride.unwrap_or(input.stride);
    let stride = signed.unsigned_abs() as usize;
    if stride < input.width * 4 || sample.bytes.len() < stride * input.height {
        return Err("Invalid decoded video frame".into());
    }
    let scale = (width as f64 / input.width as f64).min(height as f64 / input.height as f64)
        * (1.0 - cfg.padding);
    let fw = (input.width as f64 * scale)
        .round()
        .clamp(1.0, width as f64) as usize;
    let fh = (input.height as f64 * scale)
        .round()
        .clamp(1.0, height as f64) as usize;
    let left = (width - fw) / 2;
    let top = (height - fh) / 2;
    if cfg.automatic_zoom {
        let zoom = cfg.zoom;
        cfg.zoom = 1.0;
        if let Some((x, y, age)) = pointer.recent_click {
            let blend = (age / 0.22).min((1.8 - age) / 0.45).clamp(0.0, 1.0);
            let blend = blend * blend * (3.0 - 2.0 * blend);
            cfg.zoom = 1.0 + (zoom - 1.0) * blend;
            cfg.focus = (x, y);
        }
    }
    let x_range = input.width as f64 / cfg.zoom;
    let y_range = input.height as f64 / cfg.zoom;
    let x0 =
        (cfg.focus.0 * input.width as f64 - x_range / 2.0).clamp(0.0, input.width as f64 - x_range);
    let y0 = (cfg.focus.1 * input.height as f64 - y_range / 2.0)
        .clamp(0.0, input.height as f64 - y_range);
    if fw < width || fh < height {
        for (row, pixels) in frame.chunks_exact_mut(width * 4).rev().enumerate() {
            let t = row as f64 / (height - 1).max(1) as f64;
            let other = cfg.background_alt.unwrap_or(cfg.background);
            let mix = |channel: usize| {
                (f64::from(cfg.background[channel]) * (1.0 - t) + f64::from(other[channel]) * t)
                    .round() as u8
            };
            let color = [mix(0), mix(1), mix(2), 255];
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.copy_from_slice(&color);
            }
        }
    }
    for y in 0..fh {
        let source_y = (y0 + y as f64 / fh as f64 * y_range) as usize;
        let source_y = if signed < 0 {
            input.height - 1 - source_y
        } else {
            source_y
        };
        let src = &sample.bytes[source_y * stride..][..input.width * 4];
        let dst = &mut frame[((height - 1 - top - y) * width + left) * 4..][..fw * 4];
        if fw == input.width && cfg.zoom == 1.0 {
            dst.copy_from_slice(src);
            continue;
        }
        for (x, pixel) in dst.chunks_exact_mut(4).enumerate() {
            let source_x = (x0 + x as f64 / fw as f64 * x_range) as usize;
            pixel.copy_from_slice(&src[source_x * 4..][..4]);
        }
    }
    if cfg.cursor != CursorStyle::Hidden {
        let position = |x: f64, y: f64| {
            let u = (x * input.width as f64 - x0) / x_range;
            let v = (y * input.height as f64 - y0) / y_range;
            ((0.0..1.0).contains(&u) && (0.0..1.0).contains(&v)).then_some((
                left as i32 + (u * fw as f64) as i32,
                top as i32 + (v * fh as f64) as i32,
            ))
        };
        let mut paint = Overlay {
            frame,
            width,
            height,
            clip: (
                left as i32,
                top as i32,
                (left + fw) as i32,
                (top + fh) as i32,
            ),
        };
        let highlight = match cfg.cursor {
            CursorStyle::BlueClicks => Some(([245, 158, 66], 1.0, false)),
            CursorStyle::OrangeClicks => Some(([28, 144, 255], 1.0, false)),
            CursorStyle::GreenClicks => Some(([97, 230, 91], 1.0, false)),
            CursorStyle::LargeBlueClicks => Some(([245, 158, 66], 1.6, false)),
            CursorStyle::OrangePulse => Some(([28, 144, 255], 1.2, true)),
            _ => None,
        };
        if let Some((color, size, filled)) = highlight {
            if let Some((x, y, age)) = pointer.recent_click.filter(|(_, _, age)| *age < 0.55) {
                if let Some(center) = position(x, y) {
                    paint.ripple(center, age / 0.55, color, size, filled);
                }
            }
        }
        if let Some((x, y)) = pointer.point {
            if let Some(tip) = position(x, y) {
                paint.arrow(tip, cfg.cursor == CursorStyle::LargeArrow);
            }
        }
    }
    Ok(())
}

struct Overlay<'a> {
    frame: &'a mut [u8],
    width: usize,
    height: usize,
    clip: (i32, i32, i32, i32),
}

impl Overlay<'_> {
    fn blend(&mut self, x: i32, y: i32, color: [u8; 3], alpha: f64) {
        let (left, top, right, bottom) = self.clip;
        if x < left || x >= right || y < top || y >= bottom {
            return;
        }
        let index = ((self.height - 1 - y as usize) * self.width + x as usize) * 4;
        for (out, color) in self.frame[index..index + 3].iter_mut().zip(color) {
            *out = (f64::from(*out) * (1.0 - alpha) + f64::from(color) * alpha).round() as u8;
        }
    }

    fn ripple(
        &mut self,
        (x, y): (i32, i32),
        progress: f64,
        color: [u8; 3],
        scale: f64,
        filled: bool,
    ) {
        let size = (self.height as f64 * 0.025 * scale).clamp(8.0, 80.0);
        let radius = size
            * if filled {
                0.72 + (progress * std::f64::consts::PI).sin() * 0.3
            } else {
                0.35 + progress
            };
        let thickness = (size / 7.0).max(1.7);
        let limit = (radius + thickness).ceil() as i32;
        for dy in -limit..=limit {
            for dx in -limit..=limit {
                let distance = f64::from(dx).hypot(f64::from(dy));
                if (filled && distance <= radius)
                    || (!filled && (distance - radius).abs() <= thickness)
                {
                    let opacity = if filled { 0.52 } else { 0.85 };
                    self.blend(x + dx, y + dy, color, opacity * (1.0 - progress));
                }
            }
        }
    }

    fn arrow(&mut self, (tip_x, tip_y): (i32, i32), large: bool) {
        // A white pointer with a dark outline stays visible on light and dark scenes.
        let points = [
            (0.0, 0.0),
            (0.0, 1.0),
            (0.20, 0.77),
            (0.34, 1.07),
            (0.47, 1.0),
            (0.33, 0.70),
            (0.64, 0.70),
        ];
        let scale = (self.height as f64 * if large { 0.047 } else { 0.025 })
            .clamp(12.0, if large { 73.0 } else { 44.0 });
        let inside = |x: f64, y: f64| {
            points
                .iter()
                .zip(points.iter().cycle().skip(1))
                .filter(|((a, b), (c, d))| {
                    (*b > y) != (*d > y) && x < (c - a) * (y - b) / (d - b) + a
                })
                .count()
                % 2
                != 0
        };
        for y in -1..=(scale * 1.1) as i32 {
            for x in -1..=(scale * 0.7) as i32 {
                let (u, v) = ((x as f64 + 0.5) / scale, (y as f64 + 0.5) / scale);
                if inside(u, v) {
                    let outline = [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)]
                        .into_iter()
                        .any(|(dx, dy)| !inside(u + dx / scale, v + dy / scale));
                    self.blend(
                        tip_x + x,
                        tip_y + y,
                        if outline { [22; 3] } else { [246; 3] },
                        1.0,
                    );
                }
            }
        }
    }
}
pub(super) struct GifWriter {
    wic: IWICImagingFactory,
    encoder: IWICBitmapEncoder,
    size: (u32, u32),
    top_down: Vec<u8>,
}

impl GifWriter {
    pub(super) fn new(path: &Path, width: usize, height: usize) -> Result<Self> {
        unsafe {
            let wic: IWICImagingFactory = CoCreateInstance(
                &CLSID_WICImagingFactory,
                None::<&IUnknown>,
                CLSCTX_INPROC_SERVER,
            )?;
            let stream = wic.CreateStream()?;
            stream.InitializeFromFilename(pc(&wz(&path.to_string_lossy())), GENERIC_WRITE.0)?;
            let encoder = wic.CreateEncoder(&GUID_ContainerFormatGif, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let metadata = encoder.GetMetadataQueryWriter()?;
            let application = wic.CreateQueryWriter(&GUID_MetadataFormatAPE, std::ptr::null())?;
            let name = b"NETSCAPE2.0";
            let forever = [3u8, 1, 0, 0, 0];
            application.SetMetadataByName(
                comum::windows::core::w!("/Application"),
                &InitPropVariantFromBuffer(name.as_ptr().cast(), name.len() as u32)?,
            )?;
            application.SetMetadataByName(
                comum::windows::core::w!("/Data"),
                &InitPropVariantFromBuffer(forever.as_ptr().cast(), forever.len() as u32)?,
            )?;
            metadata.SetMetadataByName(
                comum::windows::core::w!("/appext"),
                &PROPVARIANT::from(application.cast::<IUnknown>()?),
            )?;
            Ok(Self {
                wic,
                encoder,
                size: (width as u32, height as u32),
                top_down: vec![0; width * height * 4],
            })
        }
    }

    pub(super) fn write(&mut self, data: &[u8], delay: u16) -> Result<()> {
        let (width, height) = self.size;
        let stride = width as usize * 4;
        for (dst, src) in self
            .top_down
            .chunks_exact_mut(stride)
            .zip(data.chunks_exact(stride).rev())
        {
            dst.copy_from_slice(src);
        }
        unsafe {
            let bmp = self.wic.CreateBitmapFromMemory(
                width,
                height,
                &GUID_WICPixelFormat32bppBGR,
                stride as u32,
                &self.top_down,
            )?;
            let palette = self.wic.CreatePalette()?;
            palette.InitializeFromBitmap(&bmp, 256, false)?;
            let converter = self.wic.CreateFormatConverter()?;
            converter.Initialize(
                &bmp,
                &GUID_WICPixelFormat8bppIndexed,
                WICBitmapDitherTypeErrorDiffusion,
                &palette,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let mut frame = None;
            self.encoder
                .CreateNewFrame(&mut frame, std::ptr::null_mut())?;
            let frame = frame.ok_or_else(|| Error::from(E_FAIL))?;
            frame.Initialize(None)?;
            frame.SetSize(width, height)?;
            let mut format = GUID_WICPixelFormat8bppIndexed;
            frame.SetPixelFormat(&mut format)?;
            frame.SetPalette(&palette)?;
            let metadata = frame.GetMetadataQueryWriter()?;
            metadata.SetMetadataByName(
                comum::windows::core::w!("/grctlext/Delay"),
                &PROPVARIANT::from(delay),
            )?;
            metadata.SetMetadataByName(
                comum::windows::core::w!("/grctlext/Disposal"),
                &PROPVARIANT::from(1u8),
            )?;
            frame.WriteSource(&converter, std::ptr::null())?;
            frame.Commit()?;
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Result<()> {
        unsafe { self.encoder.Commit()? };
        Ok(())
    }
}

enum Writer {
    Mp4(Encoder),
    Gif(GifWriter),
}

struct AudioTrack {
    reader: IMFSourceReader,
    pending: Option<Sample>,
    eof: bool,
    segment: usize,
}

impl AudioTrack {
    fn open(path: &Path, start: i64) -> Result<Option<Self>> {
        let reader = reader(path)?;
        unsafe {
            if reader.GetNativeMediaType(AUDIO, 0).is_err() {
                return Ok(None);
            }
            reader.SetCurrentMediaType(AUDIO, None, &audio_type(&MFAudioFormat_PCM)?)?;
            reader.SetStreamSelection(VIDEO, false)?;
        }
        seek(&reader, start)?;
        Ok(Some(Self {
            reader,
            pending: None,
            eof: false,
            segment: 0,
        }))
    }

    fn advance(&mut self, writer: &Encoder, timeline: &Timeline, output_until: i64) -> Result<()> {
        while let Some(&segment) = timeline.segments().get(self.segment) {
            let until = (output_until - segment.output_start).min(segment.source.duration());
            if until <= 0 {
                break;
            }
            self.write_until(writer, segment, segment.source.start + until)?;
            if until < segment.source.duration() {
                break;
            }
            self.segment += 1;
            if let Some(next) = timeline.segments().get(self.segment) {
                seek(&self.reader, next.source.start)?;
                self.pending = None;
                self.eof = false;
            }
        }
        Ok(())
    }

    fn write_until(&mut self, writer: &Encoder, segment: Segment, until: i64) -> Result<()> {
        let Span { start, end } = segment.source;
        let frames_at = |time: i64| (time * i64::from(AUDIO_RATE)) / TICKS;
        while !self.eof {
            if self.pending.is_none() {
                self.pending = next_sample(&self.reader, AUDIO, None)?;
            }
            let Some(sample) = self.pending.as_ref() else {
                self.eof = true;
                break;
            };
            if sample.time >= until {
                break;
            }
            let frames = (sample.bytes.len() / AUDIO_FRAME_BYTES) as i64;
            let start_frame = frames_at(start - sample.time).clamp(0, frames);
            let end_frame = frames_at(end - sample.time).clamp(0, frames);
            if end_frame > start_frame {
                writer.write_audio(
                    &sample.bytes[start_frame as usize * AUDIO_FRAME_BYTES
                        ..end_frame as usize * AUDIO_FRAME_BYTES],
                    frames_at(segment.output_start)
                        + (frames_at(sample.time - start) + start_frame).max(0),
                )?;
            }
            self.pending = None;
        }
        Ok(())
    }
}

#[cfg(test)]
fn save(
    source: &Path,
    destination: &Path,
    cfg: Settings,
    cancelled: &AtomicBool,
    progress: impl FnMut(u8),
) -> Result<()> {
    save_with_cuts(source, destination, cfg, &[], cancelled, progress)
}

pub(super) fn save_with_cuts(
    source: &Path,
    destination: &Path,
    cfg: Settings,
    cuts: &[Span],
    cancelled: &AtomicBool,
    progress: impl FnMut(u8),
) -> Result<()> {
    if same_file(source, destination) {
        return Err("The export cannot replace the original recording".into());
    }
    let _mf = MediaFoundation::start()?;
    let parent = destination
        .parent()
        .ok_or("Missing destination directory")?;
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let temp = parent.join(format!(
        ".wacos-studio-{}-{unique}.{}",
        std::process::id(),
        cfg.format.extension()
    ));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = transcode(source, &temp, cfg, cuts, cancelled, progress).and_then(|()| {
        if cancelled.load(Ordering::Acquire) || same_file(source, destination) {
            return Err("Export cancelled or destination is the original recording".into());
        }
        std::fs::rename(&temp, destination)?;
        Ok(())
    });
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}

pub(super) fn same_file(source: &Path, destination: &Path) -> bool {
    let same_path = std::fs::canonicalize(source)
        .ok()
        .zip(std::fs::canonicalize(destination).ok())
        .is_some_and(|(source, output)| {
            source
                .to_string_lossy()
                .eq_ignore_ascii_case(&output.to_string_lossy())
        });
    fn identity(path: &Path) -> Option<(u32, u32, u32)> {
        let file = std::fs::File::open(path).ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info).ok()? };
        Some((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }
    same_path
        || identity(source)
            .zip(identity(destination))
            .is_some_and(|(source, destination)| source == destination)
}

fn transcode(
    source: &Path,
    output: &Path,
    mut cfg: Settings,
    cuts: &[Span],
    cancelled: &AtomicBool,
    mut progress: impl FnMut(u8),
) -> Result<()> {
    let mut video = VideoFrames::open(source)?;
    let mut camera = camera_frames(source);
    let video_length = duration(&video.reader)?;
    let mut bounds = Span::seconds(cfg.start, cfg.end);
    bounds.end = bounds.end.min(video_length);
    let Span { start, end } = bounds;
    if start < 0
        || end <= start
        || !matches!(cfg.fps, 10 | 15 | 24 | 30 | 60)
        || !(1.0..=3.0).contains(&cfg.zoom)
        || !(0.0..=0.4).contains(&cfg.padding)
    {
        return Err("Invalid export settings".into());
    }
    let timeline = Timeline::new(bounds, cuts);
    let length = timeline.duration();
    let first = timeline
        .segments()
        .first()
        .ok_or("The cuts remove the entire video")?
        .source
        .start;
    if cfg.format == Format::Gif {
        cfg.fps = cfg.fps.min(30);
        cfg.max_height = cfg.max_height.min(720);
    }
    let (width, height) = output_size(&video.input, cfg);
    let mut audio = if cfg.format == Format::Mp4 {
        AudioTrack::open(source, first)?
    } else {
        None
    };
    let mut writer = match cfg.format {
        Format::Mp4 => Writer::Mp4(Encoder::with_fps(
            output,
            width as i32,
            height as i32,
            audio.is_some(),
            cfg.fps,
        )?),
        Format::Gif => Writer::Gif(GifWriter::new(output, width, height)?),
    };
    let mut frame = vec![0; width * height * 4];
    let pointer = Track::load(source);
    let mut motion = MotionPreview::default();
    let mut index = 0i64;
    let fps = i64::from(cfg.fps);
    let mut previous_segment = None;
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Err("Export cancelled".into());
        }
        let stamp = index * TICKS / fps;
        let Some((segment, deadline)) = timeline.source_at(stamp) else {
            break;
        };
        if previous_segment != Some(segment) {
            motion.at = None;
            previous_segment = Some(segment);
        }
        let sample = video.at(deadline)?.ok_or("No video frames")?;
        composite_movie(
            &mut frame,
            (width, height),
            deadline,
            sample,
            camera.as_mut(),
            cfg,
            pointer.at(deadline),
            &mut motion,
        )?;
        let next_stamp = ((index + 1) * TICKS / fps).min(length);
        match &mut writer {
            Writer::Mp4(writer) => {
                writer.write_for(&frame, stamp, next_stamp - stamp)?;
                if let Some(audio) = &mut audio {
                    audio.advance(writer, &timeline, next_stamp)?;
                }
            }
            Writer::Gif(writer) => {
                writer.write(
                    &frame,
                    ((next_stamp / 100_000 - stamp / 100_000).max(1)) as u16,
                )?;
            }
        }
        progress((stamp * 100 / length) as u8);
        index += 1;
    }
    match writer {
        Writer::Mp4(writer) => writer.finish()?,
        Writer::Gif(writer) => writer.finish()?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires H.264/AAC and WIC GIF codecs; synthetic video and tones only"]
    fn two_retained_segments_keep_color_order_and_audio_after_the_cut() {
        let _mf = MediaFoundation::start().unwrap();
        let folder = Scratch::new("interior-cut");
        let source = folder.0.join("three-sections.mp4");
        let mut writer = Encoder::with_fps(&source, 320, 240, true, 30).unwrap();
        let colors = [[25, 30, 230, 255], [30, 230, 35, 255], [230, 31, 30, 255]];
        for i in 0..45 {
            let section = (i / 15) as usize;
            writer
                .write(&colors[section].repeat(320 * 240), i * TICKS / 30)
                .unwrap();
            let z = [440.0, 0.0, 660.0][section];
            let wave: Vec<u8> = (0..1600)
                .flat_map(|sample| {
                    let phase = (i * 1600 + sample) as f64 * z * std::f64::consts::TAU
                        / f64::from(AUDIO_RATE);
                    let bits = ((phase.sin() * 8500.0) as i16).to_le_bytes();
                    [bits[0], bits[1], bits[0], bits[1]]
                })
                .collect();
            writer.write_audio(&wave, i * 1600).unwrap();
        }
        writer.finish().unwrap();

        let mp4 = folder.0.join("joined.mp4");
        let gif = folder.0.join("joined.gif");
        let cfg = Settings {
            start: 0.0,
            end: 1.5,
            ..settings(Format::Mp4)
        };
        let cuts = [Span::seconds(0.5, 1.0)];
        save_with_cuts(&source, &mp4, cfg, &cuts, &AtomicBool::new(false), |_| {}).unwrap();
        save_with_cuts(
            &source,
            &gif,
            Settings {
                format: Format::Gif,
                ..cfg
            },
            &cuts,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        let mut movie = VideoFrames::open(&mp4).unwrap();
        assert!((TICKS - 200_000..TICKS + 450_000).contains(&duration(&movie.reader).unwrap()));
        for (time, color) in [(0.23, 2), (0.73, 0)] {
            let (frame, layout) = movie.at((time * TICKS as f64) as i64).unwrap().unwrap();
            let stride = frame.stride.unwrap_or(layout.stride).unsigned_abs() as usize;
            let index = layout.height / 2 * stride + layout.width / 2 * 4;
            assert!(frame.bytes[index + color] > 170);
            assert!(frame.bytes[index + 1] < 60);
        }

        let audio = AudioTrack::open(&mp4, 0).unwrap().unwrap();
        let mut energy = [0i64; 4];
        let mut samples_in = [0i64; 4];
        while let Some(sample) = next_sample(&audio.reader, AUDIO, None).unwrap() {
            for (i, pcm) in sample.bytes.chunks_exact(AUDIO_FRAME_BYTES).enumerate() {
                let time = sample.time + i as i64 * TICKS / i64::from(AUDIO_RATE);
                let idx = match time {
                    2_000_000..=3_000_000 => 0,
                    4_700_000..=4_950_000 => 1,
                    5_050_000..=5_300_000 => 2,
                    7_000_000..=8_000_000 => 3,
                    _ => continue,
                };
                let value = i64::from(i16::from_le_bytes([pcm[0], pcm[1]]));
                energy[idx] += value.abs();
                samples_in[idx] += 1;
            }
        }
        for i in 0..4 {
            assert!(
                samples_in[i] > 0 && energy[i] / samples_in[i] > 2000,
                "missing or muted output audio in time band {i}"
            );
        }
        unsafe {
            let wic: IWICImagingFactory = CoCreateInstance(
                &CLSID_WICImagingFactory,
                None::<&IUnknown>,
                CLSCTX_INPROC_SERVER,
            )
            .unwrap();
            let decoder = wic
                .CreateDecoderFromFilename(
                    pc(&wz(&gif.to_string_lossy())),
                    None,
                    comum::windows::Win32::Foundation::GENERIC_READ,
                    WICDecodeMetadataCacheOnLoad,
                )
                .unwrap();
            assert_eq!(decoder.GetFrameCount().unwrap(), 15);
            for (i, channel) in [(0, 2usize), (14, 0usize)] {
                let image = decoder.GetFrame(i).unwrap();
                let color = wic.CreateFormatConverter().unwrap();
                color
                    .Initialize(
                        &image,
                        &GUID_WICPixelFormat32bppBGRA,
                        WICBitmapDitherTypeNone,
                        None,
                        0.0,
                        WICBitmapPaletteTypeCustom,
                    )
                    .unwrap();
                let mut pixel = [0; 4];
                let region = WICRect {
                    X: 120,
                    Y: 120,
                    Width: 1,
                    Height: 1,
                };
                color.CopyPixels(&region, 4, &mut pixel).unwrap();
                assert!(
                    pixel[channel] > 170 && pixel[1] < 65,
                    "wrong retained GIF frame: {pixel:?}"
                );
            }
        }
    }

    fn settings(format: Format) -> Settings {
        Settings {
            start: 0.2,
            end: 0.7,
            fps: 15,
            max_height: 480,
            aspect: Aspect::Square,
            background: [23, 18, 12],
            background_alt: None,
            padding: 0.1,
            zoom: 1.0,
            focus: (0.5, 0.5),
            cursor: CursorStyle::Hidden,
            automatic_zoom: false,
            ramp_zoom: false,
            camera: None,
            motion: 0,
            format,
        }
    }

    struct Scratch(std::path::PathBuf);
    impl Scratch {
        fn new(suffix: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("wacos-studio-test-{suffix}-{}", std::process::id()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            if let Ok(files) = std::fs::read_dir(&self.0) {
                for file in files.flatten() {
                    let _ = std::fs::remove_file(file.path());
                }
            }
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn refuses_export_to_source_through_equivalent_paths() {
        let folder = Scratch::new("paths");
        let source = folder.0.join("original.mp4");
        std::fs::write(&source, b"source fixture").unwrap();
        let mut aliases = vec![source.clone(), folder.0.join(".").join("ORIGINAL.MP4")];
        let hard_link = folder.0.join("hard link.mp4");
        if std::fs::hard_link(&source, &hard_link).is_ok() {
            aliases.push(hard_link);
        }
        for alias in aliases {
            assert!(same_file(&source, &alias));
            assert!(save(
                &source,
                &alias,
                settings(Format::Mp4),
                &AtomicBool::new(false),
                |_| {}
            )
            .is_err());
        }
        assert_eq!(std::fs::read(&source).unwrap(), b"source fixture");
    }

    #[test]
    #[ignore = "requires Windows Media Foundation H.264 and WIC GIF codecs; synthetic file only"]
    fn trimmed_mp4_and_animated_gif_keep_orientation_and_expected_duration() {
        let _mf = MediaFoundation::start().unwrap();
        let folder = Scratch::new("export");
        let source = folder.0.join("fixture.mp4");
        let mut writer = Encoder::with_fps(&source, 320, 240, true, 30).unwrap();
        let mut frame = vec![0; 320 * 240 * 4];
        for (y, row) in frame.chunks_exact_mut(320 * 4).enumerate() {
            for pixel in row.chunks_exact_mut(4) {
                pixel.copy_from_slice(if y >= 120 {
                    &[0, 0, 230, 255]
                } else {
                    &[230, 0, 0, 255]
                });
            }
        }
        for i in 0..30 {
            writer.write(&frame, i * TICKS / 30).unwrap();
            let tone = [0x00, 0x10, 0x00, 0x10].repeat(1600);
            writer.write_audio(&tone, i * 1600).unwrap();
        }
        writer.finish().unwrap();
        let camera_path = camera_recording::path(&source);
        std::fs::create_dir(camera_path.parent().unwrap()).unwrap();
        let mut camera = Encoder::with_fps(&camera_path, 120, 90, false, 30).unwrap();
        let camera_frame = [59, 222, 41, 255].repeat(120 * 90);
        for i in 0..30 {
            camera.write(&camera_frame, i * TICKS / 30).unwrap();
        }
        camera.finish().unwrap();
        let mp4 = folder.0.join("edit.mp4");
        let gif = folder.0.join("edit.gif");
        let cancel = AtomicBool::new(false);
        let look = Appearance {
            corner: camera_recording::Corner::TopRight,
            size: 0.30,
            round: false,
        };
        let mp4_settings = Settings {
            camera: Some(look),
            motion: 18,
            ..settings(Format::Mp4)
        };
        let gif_settings = Settings {
            format: Format::Gif,
            ..mp4_settings
        };
        save(&source, &mp4, mp4_settings, &cancel, |_| {}).unwrap();
        save(&source, &gif, gif_settings, &cancel, |_| {}).unwrap();
        std::fs::remove_file(&camera_path).unwrap();
        std::fs::remove_dir(camera_path.parent().unwrap()).unwrap();
        let mp4_reader = reader(&mp4).unwrap();
        assert!((4_900_000..5_500_000).contains(&duration(&mp4_reader).unwrap()));
        unsafe {
            let video = mp4_reader.GetNativeMediaType(VIDEO, 0).unwrap();
            assert_eq!(
                video.GetUINT64(&MF_MT_FRAME_SIZE).unwrap(),
                (240u64 << 32) | 240
            );
            assert!(mp4_reader.GetNativeMediaType(AUDIO, 0).is_ok());
            let wic: IWICImagingFactory = CoCreateInstance(
                &CLSID_WICImagingFactory,
                None::<&IUnknown>,
                CLSCTX_INPROC_SERVER,
            )
            .unwrap();
            let decoder = wic
                .CreateDecoderFromFilename(
                    pc(&wz(&gif.to_string_lossy())),
                    None,
                    comum::windows::Win32::Foundation::GENERIC_READ,
                    WICDecodeMetadataCacheOnLoad,
                )
                .unwrap();
            assert_eq!(decoder.GetFrameCount().unwrap(), 8);
            let mut loop_id = PROPVARIANT::default();
            assert!(decoder
                .GetMetadataQueryReader()
                .unwrap()
                .GetMetadataByName(
                    comum::windows::core::w!("/appext/Application"),
                    &mut loop_id
                )
                .is_ok());
            let first = decoder.GetFrame(0).unwrap();
            let cv = wic.CreateFormatConverter().unwrap();
            cv.Initialize(
                &first,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .unwrap();
            let mut bgra = vec![0; 240 * 240 * 4];
            cv.CopyPixels(std::ptr::null(), 240 * 4, &mut bgra).unwrap();
            let top = &bgra[(65 * 240 + 120) * 4..][..4];
            let bottom = &bgra[(175 * 240 + 120) * 4..][..4];
            let webcam = &bgra[(45 * 240 + 195) * 4..][..4];
            assert!(top[2] > 170 && top[0] < 30, "top {top:?}");
            assert!(bottom[0] > 170 && bottom[2] < 30, "bottom {bottom:?}");
            assert!(
                webcam[1] > 180 && webcam[2] < 70 && webcam[0] < 90,
                "camera {webcam:?}"
            );
        }
        let mut exported = VideoFrames::open(&mp4).unwrap();
        let (frame, layout) = exported.at(1_000_000).unwrap().unwrap();
        let stride = frame.stride.unwrap_or(layout.stride);
        let y = if stride < 0 { layout.height - 46 } else { 45 };
        let index = y * stride.unsigned_abs() as usize + 195 * 4;
        let camera = &frame.bytes[index..index + 3];
        assert!(
            camera[1] > 170 && camera[2] < 80,
            "exported video is autonomous after removing the camera track: {camera:?}"
        );
    }

    #[test]
    fn motion_blur_blends_only_consecutive_frames() {
        let mut motion = MotionPreview::default();
        let mut before = vec![40, 35, 30, 255];
        motion.apply(&mut before, 0, (1, 1), 20);
        let mut next = vec![200, 145, 130, 255];
        motion.apply(&mut next, TICKS / 30, (1, 1), 20);
        assert_eq!(next, [168, 123, 110, 255]);
        let mut seeked = vec![250, 230, 190, 255];
        motion.apply(&mut seeked, 3 * TICKS, (1, 1), 20);
        assert_eq!(seeked, [250, 230, 190, 255]);
    }
}
