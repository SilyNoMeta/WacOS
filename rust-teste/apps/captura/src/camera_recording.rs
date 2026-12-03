use crate::localized;
use comum::windows::core::{implement, Error, Result, GUID, HRESULT, PWSTR};
use comum::windows::Win32::Foundation::E_FAIL;
use comum::windows::Win32::Media::MediaFoundation::*;
use comum::windows::Win32::System::Com::CoTaskMemFree;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
pub(super) const CAMERA_WIDTH: usize = 480;
pub(super) const CAMERA_HEIGHT: usize = 360;

pub(crate) fn path(video: &Path) -> PathBuf {
    let basename = video.file_name().unwrap_or_default();
    video.with_file_name(".wacos-studio").join(basename)
}

#[derive(Clone, Copy)]
pub(crate) enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    FullFrame,
}

#[derive(Clone, Copy)]
pub(crate) struct Appearance {
    pub corner: Corner,
    pub size: f64,
    pub round: bool,
}

#[implement(IMFSourceReaderCallback)]
struct Callback {
    frames: SyncSender<Result<Vec<u8>>>,
}

impl IMFSourceReaderCallback_Impl for Callback_Impl {
    fn OnReadSample(
        &self,
        status: HRESULT,
        _: u32,
        flags: u32,
        _: i64,
        sample: Option<&IMFSample>,
    ) -> Result<()> {
        let frame = (|| {
            status.ok()?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Err(E_FAIL.into());
            }
            let Some(sample) = sample else {
                return Ok(Vec::new());
            };
            let buffer = unsafe { sample.ConvertToContiguousBuffer()? };
            let (mut data, mut size) = (std::ptr::null_mut(), 0);
            unsafe {
                buffer.Lock(&mut data, None, Some(&mut size))?;
                let bytes = std::slice::from_raw_parts(data, size as usize).to_vec();
                buffer.Unlock()?;
                Ok(bytes)
            }
        })();
        let _ = self.frames.try_send(frame);
        Ok(())
    }

    fn OnEvent(&self, _: u32, _: Option<&IMFMediaEvent>) -> Result<()> {
        Ok(())
    }

    fn OnFlush(&self, _: u32) -> Result<()> {
        Ok(())
    }
}

pub(super) struct Camera {
    source: IMFMediaSource,
    reader: IMFSourceReader,
    frames: Receiver<Result<Vec<u8>>>,
    dimensions: (usize, usize, i32),
    last: Option<(Vec<u8>, Instant)>,
}

impl Camera {
    pub(super) fn open(preferred: u64) -> std::result::Result<Self, String> {
        Self::start(preferred).map_err(|error| {
            format!(
                "{} {error}",
                localized(
                    "Não foi possível iniciar a câmera.",
                    "Couldn’t start the camera.",
                    "Impossible d’activer la caméra."
                )
            )
        })
    }

    fn start(preferred: u64) -> Result<Self> {
        let source = camera_source(preferred)?;
        let (frames, receive) = mpsc::sync_channel(1);
        let callback: IMFSourceReaderCallback = Callback { frames }.into();
        let opening = (|| unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 3)?;
            let attributes = attributes.ok_or_else(|| Error::from(E_FAIL))?;
            attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            attributes.SetUINT32(&MF_SOURCE_READER_DISCONNECT_MEDIASOURCE_ON_SHUTDOWN, 1)?;
            attributes.SetUnknown(&MF_SOURCE_READER_ASYNC_CALLBACK, &callback)?;
            let reader = MFCreateSourceReaderFromMediaSource(&source, &attributes)?;
            let rgb = MFCreateMediaType()?;
            rgb.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            rgb.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(STREAM, None, &rgb)?;
            let current = reader.GetCurrentMediaType(STREAM)?;
            let dimensions = current.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (width, height) = ((dimensions >> 32) as usize, (dimensions as u32) as usize);
            if width == 0 || height == 0 {
                return Err(E_FAIL.into());
            }
            let stride = current
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map(|stride| stride as i32)
                .unwrap_or(-(width as i32 * 4));
            reader.ReadSample(STREAM, 0, None, None, None, None)?;
            Ok((reader, (width, height, stride)))
        })();
        match opening {
            Ok((reader, dimensions)) => Ok(Self {
                source,
                reader,
                dimensions,
                frames: receive,
                last: None,
            }),
            Err(error) => {
                let _ = unsafe { source.Shutdown() };
                Err(error)
            }
        }
    }

    pub(super) fn read(&mut self) -> Result<Option<(&[u8], (usize, usize, i32))>> {
        match self.frames.try_recv() {
            Ok(frame) => {
                let frame = frame?;
                if !frame.is_empty() {
                    self.last = Some((frame, Instant::now()));
                }
                unsafe { self.reader.ReadSample(STREAM, 0, None, None, None, None)? };
            }
            Err(TryRecvError::Disconnected) => return Err(E_FAIL.into()),
            Err(TryRecvError::Empty) => (),
        }
        Ok(self
            .last
            .as_ref()
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(2))
            .map(|(frame, _)| (frame.as_slice(), self.dimensions)))
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        unsafe {
            let _ = self.reader.Flush(STREAM);
            let _ = self.source.Shutdown();
        }
    }
}

fn camera_endpoints() -> Result<Vec<IMFActivate>> {
    unsafe {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.ok_or_else(|| Error::from(E_FAIL))?;
        attributes.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )?;
        let (mut cameras, mut count) = (std::ptr::null_mut(), 0);
        MFEnumDeviceSources(&attributes, &mut cameras, &mut count)?;
        if cameras.is_null() || count == 0 {
            CoTaskMemFree(Some(cameras.cast()));
            return Ok(Vec::new());
        }
        let items = std::slice::from_raw_parts_mut(cameras, count as usize)
            .iter_mut()
            .filter_map(Option::take)
            .collect();
        CoTaskMemFree(Some(cameras.cast()));
        Ok(items)
    }
}

fn camera_attribute(item: &IMFActivate, attribute: &GUID) -> Option<String> {
    unsafe {
        let (mut value, mut length) = (PWSTR::null(), 0);
        item.GetAllocatedString(attribute, &mut value, &mut length)
            .ok()?;
        if value.is_null() {
            return None;
        }
        let result = String::from_utf16_lossy(std::slice::from_raw_parts(value.0, length as usize));
        CoTaskMemFree(Some(value.0.cast()));
        Some(result)
    }
}

fn camera_id(symbolic_link: &str) -> u64 {
    // Keep an opaque stable identifier rather than recording a device interface path.
    symbolic_link
        .to_ascii_lowercase()
        .bytes()
        .fold(0xcbf29ce484222325u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x00000100000001b3)
        })
        .max(1)
}

pub(crate) fn choices() -> std::result::Result<Vec<(u64, String)>, String> {
    std::thread::spawn(|| -> Result<Vec<_>> {
        let _mf = crate::recording::MediaFoundation::start()?;
        Ok(camera_endpoints()?
            .into_iter()
            .filter_map(|item| {
                let link = camera_attribute(
                    &item,
                    &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
                )?;
                let title = camera_attribute(&item, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)?;
                Some((camera_id(&link), title))
            })
            .collect())
    })
    .join()
    .map_err(|_| "Camera device enumeration stopped".to_string())?
    .map_err(|error| error.to_string())
}

fn camera_source(preferred: u64) -> Result<IMFMediaSource> {
    for endpoint in camera_endpoints()? {
        let matches = preferred == 0
            || camera_attribute(
                &endpoint,
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
            )
            .is_some_and(|link| camera_id(&link) == preferred);
        if matches {
            let activated = unsafe { endpoint.ActivateObject() };
            if preferred != 0 || activated.is_ok() {
                return activated;
            }
        }
    }
    Err(E_FAIL.into())
}

pub(super) fn render_track(
    output: &mut [u8],
    source: &[u8],
    (sw, sh, stride): (usize, usize, i32),
) {
    let (width, height) = (CAMERA_WIDTH, CAMERA_HEIGHT);
    let pitch = stride.unsigned_abs() as usize;
    if source.len() < pitch * sh || pitch < sw * 4 {
        return;
    }
    let ratio = (width as f64 / sw as f64).max(height as f64 / sh as f64);
    let source_width = (width as f64 / ratio).round().clamp(1.0, sw as f64) as usize;
    let source_height = (height as f64 / ratio).round().clamp(1.0, sh as f64) as usize;
    let (source_left, source_top) = ((sw - source_width) / 2, (sh - source_height) / 2);
    for y in 0..height {
        let camera_y = source_top + y * source_height / height;
        let sy = if stride < 0 {
            sh - 1 - camera_y
        } else {
            camera_y
        };
        let dst = (height - 1 - y) * width * 4;
        for x in 0..width {
            let sx = source_left + (width - 1 - x) * source_width / width;
            let idx = sy * pitch + sx * 4;
            output[dst + x * 4..][..4].copy_from_slice(&source[idx..idx + 4]);
        }
    }
}

pub(crate) fn paint_overlay(
    output: &mut [u8],
    (width, height): (usize, usize),
    source: &[u8],
    (sw, sh, stride): (usize, usize, i32),
    look: Appearance,
) {
    let pitch = stride.unsigned_abs() as usize;
    if source.len() < pitch * sh || pitch < sw * 4 {
        return;
    }
    let short = width.min(height);
    let shorter = (short as f64 * look.size.clamp(0.10, 0.4)).round() as usize;
    let full = matches!(look.corner, Corner::FullFrame);
    let frame_h = if full {
        height
    } else {
        shorter.max(4).min(height)
    };
    let frame_w = if full {
        width
    } else if look.round {
        frame_h
    } else {
        (frame_h * 4 / 3).min(width)
    }
    .min(width);
    let margin = ((short - shorter.min(short)) / 2).min(short / 28);
    let (mx, my) = (margin.min(width - frame_w), margin.min(height - frame_h));
    let left = match look.corner {
        Corner::TopLeft | Corner::BottomLeft => mx,
        _ => width - frame_w - mx,
    };
    let top = match look.corner {
        Corner::TopLeft | Corner::TopRight => my,
        _ => height - frame_h - my,
    };
    let ratio = (frame_w as f64 / sw as f64).max(frame_h as f64 / sh as f64);
    let source_width = (frame_w as f64 / ratio).round().clamp(1.0, sw as f64) as usize;
    let source_height = (frame_h as f64 / ratio).round().clamp(1.0, sh as f64) as usize;
    let (source_left, source_top) = ((sw - source_width) / 2, (sh - source_height) / 2);
    let radius = if full {
        0.0
    } else if look.round {
        frame_h as f64 / 2.0
    } else {
        frame_h as f64 / 9.0
    };
    let edge = if full {
        0.0
    } else {
        (frame_h as f64 / 80.0).clamp(1.0, 3.0)
    };
    for y in 0..frame_h {
        let camera_y = source_top + y * source_height / frame_h;
        let sy = if stride < 0 {
            sh - 1 - camera_y
        } else {
            camera_y
        };
        let dst = ((height - 1 - top - y) * width + left) * 4;
        for x in 0..frame_w {
            let dx =
                (x as f64 + 0.5 - frame_w as f64 / 2.0).abs() - (frame_w as f64 / 2.0 - radius);
            let dy =
                (y as f64 + 0.5 - frame_h as f64 / 2.0).abs() - (frame_h as f64 / 2.0 - radius);
            let distance = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
            if distance > 0.0 {
                continue;
            }
            let sx = source_left + x * source_width / frame_w;
            let idx = sy * pitch + sx * 4;
            let pixel = if distance > -edge {
                &[235, 235, 235, 255]
            } else {
                &source[idx..idx + 4]
            };
            output[dst + x * 4..][..4].copy_from_slice(pixel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_overlay_mirrors_a_synthetic_frame_and_leaves_pixels_outside_its_circle() {
        let source = [
            0, 0, 215, 255, 215, 0, 0, 255, 0, 0, 215, 255, 215, 0, 0, 255,
        ];
        let (w, h) = (100, 100);
        let mut output = vec![40; w * h * 4];
        let mut track = vec![0; CAMERA_WIDTH * CAMERA_HEIGHT * 4];
        render_track(&mut track, &source, (2, 2, 8));
        paint_overlay(
            &mut output,
            (w, h),
            &track,
            (CAMERA_WIDTH, CAMERA_HEIGHT, -(CAMERA_WIDTH as i32 * 4)),
            Appearance {
                corner: Corner::BottomRight,
                size: 0.2,
                round: true,
            },
        );
        let pixel = |x, y| &output[((h - 1 - y) * w + x) * 4..][..4];
        assert_eq!(pixel(75, 75), [40; 4]);
        assert_eq!(pixel(83, 87), [215, 0, 0, 255]);
        assert_eq!(pixel(93, 87), [0, 0, 215, 255]);
    }
}
