use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

// A synchronous capture can supersede an older thumbnail job while it prepares its formats.
static DIRECT_COPY_GENERATION: AtomicUsize = AtomicUsize::new(0);

struct CopyResult {
    path: String,
    generation: usize,
    result: Result<()>,
}

pub(super) struct ThumbnailCopies {
    jobs: Sender<(String, usize)>,
    results: Receiver<CopyResult>,
}

impl ThumbnailCopies {
    pub(super) fn start(owner: HWND) -> std::io::Result<Self> {
        let (jobs, queue) = mpsc::channel::<(String, usize)>();
        let (completed, results) = mpsc::channel();
        let owner = owner.0 as usize;
        std::thread::Builder::new()
            .name("capture-clipboard".into())
            .spawn(move || {
                // The thumbnail can disappear while the job runs. The resident message window owns
                // the clipboard and Windows takes ownership of the published image memory.
                let owner = HWND(owner as *mut c_void);
                let apartment = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() };
                let factory = apartment.clone().and_then(|_| unsafe {
                    CoCreateInstance::<_, IWICImagingFactory>(
                        &CLSID_WICImagingFactory,
                        None,
                        CLSCTX_INPROC_SERVER,
                    )
                });
                for (path, generation) in queue {
                    let current = || generation == DIRECT_COPY_GENERATION.load(Ordering::SeqCst);
                    if !current() {
                        continue;
                    }
                    let timeout = Duration::from_secs(1);
                    let file = std::path::Path::new(&path);
                    let copy_as_file = file.extension().is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("mp4") || ext.eq_ignore_ascii_case("gif")
                    });
                    let result = if copy_as_file {
                        file_drop(file).and_then(|memory| {
                            with_clipboard(owner, timeout, current, || {
                                memory.publish(CF_HDROP.0 as u32)
                            })
                        })
                    } else {
                        factory
                            .as_ref()
                            .map_err(Clone::clone)
                            .and_then(|factory| prepare_file(factory, &path))
                            .and_then(|data| data.publish(owner, timeout, current))
                    };
                    if !current() {
                        continue;
                    }
                    if completed
                        .send(CopyResult {
                            path,
                            generation,
                            result,
                        })
                        .is_err()
                    {
                        break;
                    }
                    unsafe {
                        let _ = PostMessageW(owner, WM_APP_THUMB_COPIED, WPARAM(0), LPARAM(0));
                    }
                }
                drop(factory);
                if apartment.is_ok() {
                    unsafe {
                        CoUninitialize();
                    }
                }
            })?;
        Ok(Self { jobs, results })
    }

    pub(super) fn queue(
        &self,
        path: String,
    ) -> std::result::Result<(), mpsc::SendError<(String, usize)>> {
        let generation = DIRECT_COPY_GENERATION
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1);
        self.jobs.send((path, generation))
    }

    pub(super) fn result(&self) -> Option<(String, Result<()>)> {
        let result = self.results.try_recv().ok()?;
        (result.generation == DIRECT_COPY_GENERATION.load(Ordering::SeqCst))
            .then_some((result.path, result.result))
    }
}

struct ClipboardMemory(HGLOBAL);

impl ClipboardMemory {
    fn new(size: usize, write: impl FnOnce(&mut [u8]) -> Result<()>) -> Result<Self> {
        unsafe {
            let memory = Self(GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size)?);
            let ptr = GlobalLock(memory.0).cast::<u8>();
            if ptr.is_null() {
                return Err(Error::from_win32());
            }
            let result = write(std::slice::from_raw_parts_mut(ptr, size));
            let _ = GlobalUnlock(memory.0);
            result?;
            Ok(memory)
        }
    }

    fn publish(mut self, format: u32) -> Result<()> {
        unsafe {
            SetClipboardData(format, HANDLE(self.0 .0))?;
        }
        self.0 = HGLOBAL::default();
        Ok(())
    }
}

impl Drop for ClipboardMemory {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = GlobalFree(self.0);
            }
        }
    }
}

struct ClipboardImage {
    png: Result<ClipboardMemory>,
    dib: Result<ClipboardMemory>,
}

impl ClipboardImage {
    fn publish(self, owner: HWND, retry_for: Duration, current: impl Fn() -> bool) -> Result<()> {
        let Self { png, dib } = self;
        let png = png.and_then(|memory| {
            let format = unsafe { RegisterClipboardFormatW(w!("PNG")) };
            if format == 0 {
                Err(Error::from_win32())
            } else {
                Ok((format, memory))
            }
        });
        if let (Err(error), Err(_)) = (&png, &dib) {
            return Err(error.clone());
        }

        with_clipboard(owner, retry_for, current, || {
            let png = png.and_then(|(format, memory)| memory.publish(format));
            let dib = dib.and_then(|memory| memory.publish(CF_DIB.0 as u32));
            png.or(dib)
        })
    }
}

fn with_clipboard(
    owner: HWND,
    retry_for: Duration,
    current: impl Fn() -> bool,
    publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let deadline = Instant::now() + retry_for;
    unsafe {
        while current() {
            match OpenClipboard(owner) {
                Ok(()) => {
                    let result = if current() {
                        EmptyClipboard().and_then(|_| publish())
                    } else {
                        Ok(())
                    };
                    return result.and(CloseClipboard());
                }
                Err(error) if Instant::now() >= deadline => return Err(error),
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }
    Ok(())
}

fn file_drop(path: &std::path::Path) -> Result<ClipboardMemory> {
    use std::os::windows::ffi::OsStrExt;
    let path = path
        .metadata()
        .map(|_| path.as_os_str())
        .map_err(Error::from)?;
    let names: Vec<_> = path.encode_wide().chain([0, 0]).collect();
    let header = std::mem::size_of::<DROPFILES>();
    ClipboardMemory::new(header + names.len() * 2, |bytes| {
        // The global memory is zero initialized, so pt and fNC already have the required values.
        bytes[..4].copy_from_slice(&(header as u32).to_le_bytes());
        let wide = std::mem::offset_of!(DROPFILES, fWide);
        bytes[wide..wide + 4].copy_from_slice(&1u32.to_le_bytes());
        for (destination, name) in bytes[header..].chunks_exact_mut(2).zip(names) {
            destination.copy_from_slice(&name.to_le_bytes());
        }
        Ok(())
    })
}

fn stream_data(stream: &IStream) -> Result<ClipboardMemory> {
    unsafe {
        let mut status = STATSTG::default();
        stream.Stat(&mut status, STATFLAG_NONAME)?;
        let size = u32::try_from(status.cbSize).map_err(|_| Error::from(E_INVALIDARG))?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        ClipboardMemory::new(size as usize, |destination| {
            let mut read = 0;
            stream
                .Read(destination.as_mut_ptr().cast(), size, Some(&mut read))
                .ok()?;
            if read == size {
                Ok(())
            } else {
                Err(Error::from(E_FAIL))
            }
        })
    }
}

fn encoded_png(factory: &IWICImagingFactory, im: &Img, dpi: f32) -> Result<ClipboardMemory> {
    let stream = unsafe { CreateStreamOnHGlobal(HGLOBAL::default(), true)? };
    encode_capture(factory, im, dpi, &stream, None)?;
    stream_data(&stream)
}

fn dib_data(im: &Img, dpi: f32) -> Result<ClipboardMemory> {
    let row = im.w as usize * 4;
    let header = std::mem::size_of::<BITMAPINFOHEADER>();
    let ppm = (dpi / 0.0254).round() as i32;
    let info = BITMAPINFOHEADER {
        biSize: header as u32,
        biWidth: im.w,
        biHeight: im.h,
        biPlanes: 1,
        biBitCount: 32,
        biXPelsPerMeter: ppm,
        biYPelsPerMeter: ppm,
        ..Default::default()
    };
    ClipboardMemory::new(header + im.px.len(), |destination| {
        unsafe {
            destination
                .as_mut_ptr()
                .cast::<BITMAPINFOHEADER>()
                .write_unaligned(info);
        }
        for (src, dst) in im
            .px
            .chunks_exact(row)
            .rev()
            .zip(destination[header..].chunks_exact_mut(row))
        {
            dst.copy_from_slice(src);
            if im.alpha {
                for pixel in dst.chunks_exact_mut(4).filter(|pixel| pixel[3] != 255) {
                    let alpha = pixel[3];
                    pixel[0] = matte_white(pixel[0], alpha);
                    pixel[1] = matte_white(pixel[1], alpha);
                    pixel[2] = matte_white(pixel[2], alpha);
                    pixel[3] = 255;
                }
            } else {
                for alpha in dst[3..].iter_mut().step_by(4) {
                    *alpha = 255;
                }
            }
        }
        Ok(())
    })
}

pub(super) fn copy_image(factory: &IWICImagingFactory, im: &Img, dpi: f32, owner: HWND) -> bool {
    DIRECT_COPY_GENERATION.fetch_add(1, Ordering::SeqCst);
    ClipboardImage {
        png: encoded_png(factory, im, dpi),
        dib: dib_data(im, dpi),
    }
    .publish(owner, Duration::from_millis(200), || true)
    .is_ok()
}

fn prepare_file(factory: &IWICImagingFactory, path: &str) -> Result<ClipboardImage> {
    unsafe {
        let file = factory.CreateStream()?;
        file.InitializeFromFilename(pc(&wz(path)), GENERIC_READ.0)?;
        let stream: IStream = file.cast()?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let is_png = decoder.GetContainerFormat()? == GUID_ContainerFormatPng;
        let frame = decoder.GetFrame(0)?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let (mut width, mut height) = (0, 0);
        converter.GetSize(&mut width, &mut height)?;
        let stride = width
            .checked_mul(4)
            .ok_or_else(|| Error::from(E_INVALIDARG))?;
        let size = stride
            .checked_mul(height)
            .filter(|size| *size > 0)
            .ok_or_else(|| Error::from(E_INVALIDARG))? as usize;
        let mut px = Vec::new();
        px.try_reserve_exact(size)
            .map_err(|_| Error::from(E_OUTOFMEMORY))?;
        px.resize(size, 0);
        converter.CopyPixels(std::ptr::null(), stride, &mut px)?;
        let (mut dx, mut dy) = (96.0, 96.0);
        let _ = frame.GetResolution(&mut dx, &mut dy);
        let dpi = dx as f32;
        let im = Img {
            w: width as i32,
            h: height as i32,
            px,
            alpha: true,
        };
        let png = if is_png {
            stream_data(&stream).or_else(|_| encoded_png(factory, &im, dpi))
        } else {
            encoded_png(factory, &im, dpi)
        };
        Ok(ClipboardImage {
            png,
            dib: dib_data(&im, dpi),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_memory<T>(memory: &ClipboardMemory, len: usize, read: impl FnOnce(&[u8]) -> T) -> T {
        unsafe {
            let pixels = GlobalLock(memory.0).cast::<u8>();
            assert!(!pixels.is_null());
            let value = read(std::slice::from_raw_parts(pixels, len));
            let _ = GlobalUnlock(memory.0);
            value
        }
    }

    #[test]
    fn file_copy_payload_preserves_the_unicode_capture_path() {
        let path =
            std::env::temp_dir().join(format!("Enregistrement été {}.mp4", std::process::id()));
        std::fs::write(&path, b"fixture").unwrap();
        let data = file_drop(&path);
        std::fs::remove_file(&path).unwrap();
        let data = data.unwrap();
        let drop = HDROP(data.0 .0);
        unsafe {
            assert_eq!(DragQueryFileW(drop, u32::MAX, None), 1);
            let length = DragQueryFileW(drop, 0, None);
            let mut filename = vec![0; length as usize + 1];
            assert_eq!(DragQueryFileW(drop, 0, Some(&mut filename)), length);
            assert_eq!(
                String::from_utf16_lossy(&filename[..length as usize]),
                path.to_string_lossy()
            );
        }
    }

    #[test]
    fn large_thumbnail_prepares_original_png_and_white_matte_dib() {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            let factory = CoCreateInstance::<_, IWICImagingFactory>(
                &CLSID_WICImagingFactory,
                None,
                CLSCTX_INPROC_SERVER,
            )
            .unwrap();
            let dir = std::env::temp_dir();
            let path = dir.join(format!("wacos-thumb-copy-{}.png", std::process::id()));
            let (w, h) = (3840, 2160);
            let mut px = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    px.extend_from_slice(&[
                        (x % 207) as u8,
                        (y % 239) as u8,
                        ((x + y) % 253) as u8,
                        255,
                    ]);
                }
            }
            px[..4].copy_from_slice(&[0, 60, 200, 128]);
            let im = Img {
                w,
                h,
                px,
                alpha: true,
            };
            let stream = factory.CreateStream().unwrap();
            stream
                .InitializeFromFilename(pc(&wz(path.to_str().unwrap())), GENERIC_WRITE.0)
                .unwrap();
            encode_capture(&factory, &im, 144.0, &stream.cast().unwrap(), None).unwrap();
            drop(stream);
            let png_bytes = std::fs::read(&path).unwrap();

            let start = Instant::now();
            let data = prepare_file(&factory, path.to_str().unwrap());
            eprintln!(
                "Prepared 3840 × 2160 clipboard formats in {:?}",
                start.elapsed()
            );
            std::fs::remove_file(&path).unwrap();
            let data = data.unwrap();
            with_memory(&data.png.unwrap(), png_bytes.len(), |bytes| {
                assert_eq!(bytes, png_bytes)
            });
            let header = std::mem::size_of::<BITMAPINFOHEADER>();
            with_memory(&data.dib.unwrap(), header + im.px.len(), |bytes| {
                let info = bytes.as_ptr().cast::<BITMAPINFOHEADER>().read_unaligned();
                assert_eq!((info.biWidth, info.biHeight, info.biBitCount), (w, h, 32));
                assert_eq!(info.biXPelsPerMeter, (144.0_f32 / 0.0254).round() as i32);
                let top_row = header + ((h - 1) * w * 4) as usize;
                assert_eq!(&bytes[top_row..top_row + 4], &[127, 157, 227, 255]);
                let bottom_row = top_row - header;
                assert_eq!(
                    &bytes[header..header + 4],
                    &im.px[bottom_row..bottom_row + 4]
                );
            });
            drop(factory);
            CoUninitialize();
        }
    }
}
