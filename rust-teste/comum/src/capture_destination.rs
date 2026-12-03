//! Destinos compartilhados pela barra de menus e pelo app de Captura de Tela.

use std::collections::BTreeMap;
use std::ffi::{c_void, OsString};
use std::fs::{self, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use crate::windows::core::{w, GUID, PCWSTR};
use crate::windows::Win32::Foundation::{
    CloseHandle, HANDLE, HWND, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use crate::windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use crate::windows::Win32::System::SystemInformation::GetLocalTime;
use crate::windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use crate::windows::Win32::UI::Shell::{
    FOLDERID_AppCaptures, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Pictures,
    FOLDERID_Screenshots, FOLDERID_Videos, FileOpenDialog, IFileOpenDialog, IShellItem,
    SHCreateItemFromParsingName, SHGetKnownFolderPath, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, KF_FLAG_DONT_VERIFY, SIGDN_FILESYSPATH,
};

#[derive(Clone, Copy)]
pub enum CaptureKind {
    Screenshot,
    Recording,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageFormat {
    #[default]
    Png,
    Jpeg,
}

impl ImageFormat {
    pub fn from_setting(value: &str) -> Self {
        if value.eq_ignore_ascii_case("jpeg") || value.eq_ignore_ascii_case("jpg") {
            Self::Jpeg
        } else {
            Self::Png
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
        }
    }
}

pub const IMAGE_FORMAT_SETTING: &str = "imagem_formato";
pub const JPEG_QUALITY_SETTING: &str = "imagem_qualidade_jpeg";
pub const DEFAULT_JPEG_QUALITY: u8 = 90;

pub fn parse_jpeg_quality(value: &str) -> u8 {
    value.trim().parse::<u8>().ok().filter(|quality| (1..=100).contains(quality))
        .unwrap_or(DEFAULT_JPEG_QUALITY)
}

pub fn jpeg_quality() -> u8 {
    png_settings_path().ok().and_then(|path| crate::ajustes::ler(&path).ok())
        .and_then(|settings| settings.get(JPEG_QUALITY_SETTING).map(|value| parse_jpeg_quality(value)))
        .unwrap_or(DEFAULT_JPEG_QUALITY)
}

impl CaptureKind {
    fn file_type(self) -> (&'static str, &'static str) {
        match self {
            Self::Screenshot => ("Screenshot", "png"),
            Self::Recording => ("Recording", "mp4"),
        }
    }
}

pub const VIDEO_FOLDER_SETTING: &str = "captura_pasta_videos";

fn png_settings_path() -> io::Result<PathBuf> {
    let path = crate::ajustes::caminho_padrao().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "Capture settings folder is unavailable",
        )
    })?;
    Ok(path.with_file_name("captura.txt"))
}

pub fn png_destination() -> (i32, String) {
    png_settings_path()
        .map(|path| read_png_destination(&path))
        .unwrap_or_else(|_| (3, String::new()))
}

fn read_png_destination(path: &Path) -> (i32, String) {
    let settings = crate::ajustes::ler(path).unwrap_or_default();
    let dest = settings
        .get("destino")
        .and_then(|v| v.trim().parse::<i32>().ok())
        .unwrap_or(3)
        .clamp(0, 4);
    (dest, settings.get("outro").cloned().unwrap_or_default())
}

pub fn set_png_destination(dest: i32, other: Option<&Path>) -> io::Result<()> {
    write_png_destination(&png_settings_path()?, dest, other)
}

fn write_png_destination(path: &Path, dest: i32, other: Option<&Path>) -> io::Result<()> {
    let other = other
        .map(|p| {
            p.to_str()
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))
        })
        .transpose()?;
    update_capture_settings_at(path, |settings| {
        if let Some(value) = other {
            settings.insert("outro".into(), value.into());
        }
        settings.insert("destino".into(), dest.to_string());
    })
}

/// Mescla as chaves da captura sem apagar mudanças de outro app.
pub fn update_capture_settings(
    change: impl FnOnce(&mut BTreeMap<String, String>),
) -> io::Result<()> {
    update_capture_settings_at(&png_settings_path()?, change)
}

struct CaptureSettingsLock(HANDLE);

impl CaptureSettingsLock {
    fn acquire() -> io::Result<Self> {
        unsafe {
            let mutex = CreateMutexW(None, false, w!("Local\\WacOSCaptureSettings"))
                .map_err(io::Error::other)?;
            let error = match WaitForSingleObject(mutex, 3000) {
                WAIT_OBJECT_0 | WAIT_ABANDONED => return Ok(Self(mutex)),
                WAIT_TIMEOUT => io::Error::from(io::ErrorKind::TimedOut),
                _ => io::Error::last_os_error(),
            };
            let _ = CloseHandle(mutex);
            Err(error)
        }
    }
}

impl Drop for CaptureSettingsLock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

fn update_capture_settings_at(
    path: &Path,
    change: impl FnOnce(&mut BTreeMap<String, String>),
) -> io::Result<()> {
    let _lock = CaptureSettingsLock::acquire()?;
    fs::create_dir_all(path.parent().unwrap())?;
    let mut settings = match crate::ajustes::ler(path) {
        Ok(settings) => settings,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Default::default(),
        Err(e) => return Err(e),
    };
    change(&mut settings);
    crate::ajustes::gravar(path, &settings)
}

fn known_folder(id: &GUID) -> io::Result<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).map_err(io::Error::other)?;
        let result = PathBuf::from(OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.0.cast::<c_void>()));
        if result.is_absolute() {
            Ok(result)
        } else {
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Known folder is unavailable",
            ))
        }
    }
}

pub fn default_folder(kind: CaptureKind) -> io::Result<PathBuf> {
    let (id, parent, subdir) = match kind {
        CaptureKind::Screenshot => (&FOLDERID_Screenshots, &FOLDERID_Pictures, "Screenshots"),
        CaptureKind::Recording => (&FOLDERID_AppCaptures, &FOLDERID_Videos, "Captures"),
    };
    known_folder(id).or_else(|_| known_folder(parent).map(|p| p.join(subdir)))
}

pub fn capture_folder(kind: CaptureKind) -> io::Result<PathBuf> {
    let (path, create) = resolved_folder(kind)?;
    if create {
        fs::create_dir_all(&path)?;
    }
    Ok(path)
}

/// Retorna o destino sem criar a pasta padrão (por exemplo, ao consultar o histórico).
pub fn capture_folder_for_read(kind: CaptureKind) -> io::Result<PathBuf> {
    resolved_folder(kind).map(|(path, _)| path)
}

fn resolved_folder(kind: CaptureKind) -> io::Result<(PathBuf, bool)> {
    match kind {
        CaptureKind::Screenshot => resolve_png_folder(png_destination()),
        CaptureKind::Recording => {
            let path = crate::ajustes::setting(VIDEO_FOLDER_SETTING, "");
            resolve_video_folder(path)
        }
    }
}

// 0/1/2/3/4: Mesa, Documentos, Área de Transferência, pasta padrão, pasta escolhida.
// Uma captura pedida explicitamente como arquivo cai no padrão se 2 estiver selecionado.
fn resolve_png_folder((dest, path): (i32, String)) -> io::Result<(PathBuf, bool)> {
    match dest {
        0 => Ok((known_folder(&FOLDERID_Desktop)?, false)),
        1 => Ok((known_folder(&FOLDERID_Documents)?, false)),
        4 => resolve_custom_folder(path),
        _ => Ok((default_folder(CaptureKind::Screenshot)?, true)),
    }
}

fn resolve_video_folder(path: String) -> io::Result<(PathBuf, bool)> {
    if path.is_empty() {
        Ok((default_folder(CaptureKind::Recording)?, true))
    } else {
        resolve_custom_folder(path)
    }
}

fn resolve_custom_folder(path: String) -> io::Result<(PathBuf, bool)> {
    let path = PathBuf::from(path);
    check_folder(&path)?;
    Ok((path, false))
}

fn check_folder(path: &Path) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Folder must be an absolute path",
        ));
    }
    if !fs::metadata(path)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "Destination is not a folder",
        ));
    }
    Ok(())
}

pub fn validate_folder(path: &Path) -> io::Result<()> {
    use crate::windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    check_folder(path)?;
    static PROBES: AtomicU64 = AtomicU64::new(0);
    let probe = format!(
        ".wacos-capture-{}-{}.tmp",
        std::process::id(),
        PROBES.fetch_add(1, Ordering::Relaxed)
    );
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
        .open(path.join(probe))?;
    Ok(())
}

/// Reserva um arquivo novo para evitar sobrescrever capturas mesmo em pedidos simultâneos.
/// O chamador remove o arquivo se a captura falhar.
pub fn unique_capture_path(kind: CaptureKind) -> io::Result<PathBuf> {
    reserve_timestamped(kind, kind.file_type().1)
}

pub fn unique_animation_path() -> io::Result<PathBuf> {
    reserve_timestamped(CaptureKind::Recording, "gif")
}

pub fn unique_screenshot_path(format: ImageFormat) -> io::Result<PathBuf> {
    reserve_timestamped(CaptureKind::Screenshot, format.extension())
}

fn reserve_timestamped(kind: CaptureKind, extension: &str) -> io::Result<PathBuf> {
    let folder = capture_folder(kind)?;
    let t = unsafe { GetLocalTime() };
    let stamp = format!(
        "{:04}-{:02}-{:02} {:02}.{:02}.{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    reserve_capture_path_with_extension(&folder, kind, &stamp, extension)
}

#[cfg(test)]
fn reserve_capture_path(folder: &Path, kind: CaptureKind, stamp: &str) -> io::Result<PathBuf> {
    reserve_capture_path_with_extension(folder, kind, stamp, kind.file_type().1)
}

fn reserve_capture_path_with_extension(folder: &Path, kind: CaptureKind, stamp: &str, extension: &str) -> io::Result<PathBuf> {
    let (prefix, _) = kind.file_type();
    for n in 0..10_000 {
        let file = if n == 0 {
            format!("{prefix} {stamp}.{extension}")
        } else {
            format!("{prefix} {stamp} ({n}).{extension}")
        };
        let path = folder.join(file);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "No available capture filename",
    ))
}

pub fn pick_folder(owner: HWND, current: Option<&Path>) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let options = dialog.GetOptions().ok()?;
        dialog
            .SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
            .ok()?;
        if let Some(path) = current {
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            if let Ok(folder) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
            {
                let _ = dialog.SetFolder(&folder);
            }
        }
        dialog.Show(owner).ok()?;
        let path = dialog
            .GetResult()
            .ok()?
            .GetDisplayName(SIGDN_FILESYSPATH)
            .ok()?;
        let result = PathBuf::from(OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.0.cast::<c_void>()));
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempFolder(PathBuf);

    impl TempFolder {
        fn new() -> Self {
            let id = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
            let path = std::env::temp_dir()
                .join(format!("wacos-capture-test-{}-{id}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn capture_reservations_preserve_files_with_the_same_timestamp() {
        let dir = TempFolder::new();
        validate_folder(&dir.0).unwrap();
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
        let stamp = "2026-12-03 14.15.16";
        let png = reserve_capture_path(&dir.0, CaptureKind::Screenshot, stamp).unwrap();
        assert_eq!(
            validate_folder(&png).unwrap_err().kind(),
            io::ErrorKind::NotADirectory
        );
        fs::write(&png, b"existing capture").unwrap();
        let other_png = reserve_capture_path(&dir.0, CaptureKind::Screenshot, stamp).unwrap();
        let mp4 = reserve_capture_path(&dir.0, CaptureKind::Recording, stamp).unwrap();
        let jpg = reserve_capture_path_with_extension(&dir.0, CaptureKind::Screenshot, stamp, ImageFormat::Jpeg.extension()).unwrap();
        assert_eq!(fs::read(png).unwrap(), b"existing capture");
        assert_eq!(
            other_png.file_name().unwrap(),
            "Screenshot 2026-12-03 14.15.16 (1).png"
        );
        assert_eq!(
            mp4.file_name().unwrap(),
            "Recording 2026-12-03 14.15.16.mp4"
        );
        assert_eq!(jpg.file_name().unwrap(), "Screenshot 2026-12-03 14.15.16.jpg");
        assert_eq!(ImageFormat::from_setting(""), ImageFormat::Png);
        assert_eq!(parse_jpeg_quality(""), DEFAULT_JPEG_QUALITY);
        assert_eq!(parse_jpeg_quality("73"), 73);
    }

    #[test]
    fn legacy_png_destination_and_video_destination_reset_independently() {
        let dir = TempFolder::new();
        let png = dir.0.join("Imagens");
        let video = dir.0.join("Vídeos");
        fs::create_dir(&png).unwrap();
        fs::create_dir(&video).unwrap();
        let settings = dir.0.join("captura.txt");
        fs::write(
            &settings,
            format!(
                "\u{feff}# Captura de Tela\ndestino=4\noutro={}\ntemporizador=5\n",
                png.display()
            ),
        )
        .unwrap();
        assert_eq!(
            resolve_png_folder(read_png_destination(&settings)).unwrap(),
            (png.clone(), false)
        );
        assert_eq!(
            resolve_video_folder(video.to_string_lossy().into()).unwrap(),
            (video.clone(), false)
        );

        assert_eq!(
            resolve_video_folder(String::new()).unwrap(),
            (default_folder(CaptureKind::Recording).unwrap(), true)
        );
        assert_eq!(
            resolve_png_folder(read_png_destination(&settings)).unwrap(),
            (png, false)
        );
        write_png_destination(&settings, 3, None).unwrap();
        assert_eq!(
            resolve_png_folder(read_png_destination(&settings)).unwrap(),
            (default_folder(CaptureKind::Screenshot).unwrap(), true)
        );
        assert_eq!(
            resolve_video_folder(video.to_string_lossy().into()).unwrap(),
            (video, false)
        );
        assert_eq!(crate::ajustes::ler(&settings).unwrap()["temporizador"], "5");
    }

    #[test]
    fn simultaneous_capture_settings_edits_are_merged() {
        let dir = TempFolder::new();
        let path = dir.0.join("captura.txt");
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            s.spawn(|| {
                barrier.wait();
                write_png_destination(&path, 4, Some(&dir.0)).unwrap();
            });
            s.spawn(|| {
                barrier.wait();
                update_capture_settings_at(&path, |settings| {
                    settings.insert("temporizador".into(), "10".into());
                })
                .unwrap();
            });
        });
        let settings = crate::ajustes::ler(&path).unwrap();
        assert_eq!(settings["destino"], "4");
        assert_eq!(settings["outro"], dir.0.to_string_lossy());
        assert_eq!(settings["temporizador"], "10");
    }
}
