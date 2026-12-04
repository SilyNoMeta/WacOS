//! Medidas de armazenamento compartilhadas pela grade, lista e inspetor.
use std::collections::HashMap;
use std::cmp::Ordering;
use std::mem::{offset_of, size_of};
use std::sync::{Mutex, OnceLock};

use comum::windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use comum::windows::Win32::Storage::FileSystem::*;
use comum::windows::Win32::System::Diagnostics::Debug::{SetThreadErrorMode, SEM_FAILCRITICALERRORS};
use comum::windows::Win32::System::IO::DeviceIoControl;
use comum::windows::Win32::System::Ioctl::{
    IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, StorageDeviceProperty, STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY,
};
use comum::windows::Win32::System::SystemServices::FILE_READ_ONLY_VOLUME;
use comum::windows::Win32::System::WindowsProgramming::{DRIVE_CDROM, DRIVE_FIXED, DRIVE_REMOTE, DRIVE_REMOVABLE};
use comum::windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use comum::*;

use crate::base::{same_path, VIEW_COMPUTER};
use crate::estado::s;

pub const WM_APP_VOLUMES: u32 = WM_APP + 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VolumeKind {
    Fixed,
    Removable,
    Network,
    Cloud,
    Optical,
}

impl VolumeKind {
    pub fn from_drive_type(drive_type: u32) -> Option<Self> {
        Some(match drive_type {
            DRIVE_REMOVABLE => Self::Removable,
            DRIVE_FIXED => Self::Fixed,
            DRIVE_REMOTE => Self::Network,
            DRIVE_CDROM => Self::Optical,
            _ => return None,
        })
    }
}

#[derive(Clone)]
pub struct Volume {
    pub kind: VolumeKind,
    pub space: Option<Space>,
    pub format: Option<String>,
    pub read_only: bool,
}

#[derive(Clone, Copy)]
pub struct Space {
    pub total: u64,
    pub free: u64,
}

impl Space {
    fn new(total: u64, free: u64) -> Option<Self> {
        (total != 0).then_some(Self { total, free: free.min(total) })
    }

    pub fn used(self) -> u64 {
        self.total - self.free
    }

    pub fn fraction(self) -> f32 {
        (self.used() as f64 / self.total as f64) as f32
    }

    pub fn percent(self) -> u32 {
        (self.fraction() * 100.0).round() as u32
    }

    pub fn low(self) -> bool {
        let (free, total) = (self.free as u128, self.total as u128);
        free * 20 < total || (free * 10 < total && free < 10_000_000_000)
    }

    fn cmp_usage(self, other: Self) -> Ordering {
        ((self.used() as u128) * (other.total as u128)).cmp(&((other.used() as u128) * (self.total as u128)))
    }
}

pub fn compare_space(a: Option<Space>, b: Option<Space>, usage: bool, ascending: bool) -> Ordering {
    let order = match (a, b) {
        (Some(a), Some(b)) if usage => a.cmp_usage(b),
        (Some(a), Some(b)) => a.free.cmp(&b.free),
        (Some(_), None) => return Ordering::Less,
        (None, Some(_)) => return Ordering::Greater,
        (None, None) => Ordering::Equal,
    };
    if ascending { order } else { order.reverse() }
}

#[derive(Default)]
struct Cache {
    generation: usize,
    entries: HashMap<u8, Volume>,
    cloud_paths: Vec<String>,
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Cache::default()))
}

pub fn drive_key(path: &str) -> Option<u8> {
    match path.as_bytes() {
        [letter, b':', b'\\'] if letter.is_ascii_alphabetic() => Some(letter.to_ascii_uppercase()),
        _ => None,
    }
}

pub fn volume(path: &str) -> Option<Volume> {
    let cache = cache().lock().unwrap();
    if let Some(key) = drive_key(path) {
        return cache.entries.get(&key).cloned();
    }
    // O espaço e formato do disco local não descrevem o armazenamento do provedor.
    cache.cloud_paths.iter().any(|root| same_path(root, path)).then_some(Volume {
        kind: VolumeKind::Cloud,
        space: None,
        format: None,
        read_only: false,
    })
}

pub fn is_cloud_location(path: &str) -> bool {
    s().tag_view == VIEW_COMPUTER && volume(path).is_some_and(|v| v.kind == VolumeKind::Cloud)
}

unsafe fn external_bus(path: &str) -> bool {
    let device = wz(&format!(r"\\.\{}", &path[..2]));
    let Ok(handle) = CreateFileW(pc(&device), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) else {
        return false;
    };
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let mut buffer = [0u8; 1024];
    let mut returned = 0;
    let read = DeviceIoControl(
        handle, IOCTL_STORAGE_QUERY_PROPERTY,
        Some((&query as *const STORAGE_PROPERTY_QUERY).cast()), size_of::<STORAGE_PROPERTY_QUERY>() as u32,
        Some(buffer.as_mut_ptr().cast()), buffer.len() as u32, Some(&mut returned), None,
    );
    let _ = CloseHandle(handle);
    let offset = offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType);
    if read.is_err() || (returned as usize) < offset + size_of::<i32>() {
        return false;
    }
    let bus = STORAGE_BUS_TYPE(i32::from_ne_bytes(buffer[offset..offset + size_of::<i32>()].try_into().unwrap()));
    bus == BusTypeUsb || bus == BusType1394
}

fn query(path: &str, kind: VolumeKind) -> Volume {
    let (mut free, mut total, mut flags) = (0, 0, 0);
    let mut format = [0; 32];
    unsafe {
        // A unidade sem mídia não deve abrir diálogo de erro na thread de consulta.
        let _ = SetThreadErrorMode(SEM_FAILCRITICALERRORS, None);
        let kind = if kind == VolumeKind::Fixed && external_bus(path) { VolumeKind::Removable } else { kind };
        let path = wz(path);
        let size_ok = GetDiskFreeSpaceExW(pc(&path), Some(&mut free), Some(&mut total), None).is_ok();
        let info_ok = GetVolumeInformationW(pc(&path), None, None, None, Some(&mut flags), Some(&mut format)).is_ok();
        Volume {
            kind,
            space: size_ok.then(|| Space::new(total, free)).flatten(),
            format: info_ok.then(|| from_w(&format)).filter(|f| !f.is_empty()),
            read_only: kind == VolumeKind::Optical || (info_ok && flags & FILE_READ_ONLY_VOLUME != 0),
        }
    }
}

pub fn refresh(drives: Vec<(String, VolumeKind)>, cloud_paths: Vec<String>) {
    let generation = {
        let mut cache = cache().lock().unwrap();
        cache.generation += 1;
        cache.cloud_paths = cloud_paths;
        let previous = std::mem::take(&mut cache.entries);
        for (path, kind) in &drives {
            let key = drive_key(path).unwrap();
            let previous = previous.get(&key).filter(|v| v.kind == *kind);
            cache.entries.insert(key, previous.cloned().unwrap_or(Volume {
                kind: *kind,
                space: None,
                format: None,
                read_only: *kind == VolumeKind::Optical,
            }));
        }
        cache.generation
    };
    let hwnd = s().hwnd.0 as usize;
    for (path, kind) in drives {
        // Uma unidade de rede lenta não atrasa as outras unidades.
        let _ = std::thread::Builder::new().name("Finder volume".into()).spawn(move || {
            let data = query(&path, kind);
            let mut cache = cache().lock().unwrap();
            if cache.generation == generation {
                cache.entries.insert(drive_key(&path).unwrap(), data);
                unsafe { let _ = PostMessageW(HWND(hwnd as _), WM_APP_VOLUMES, WPARAM(generation), LPARAM(0)); }
            }
        });
    }
}

pub fn current_update(generation: usize) -> bool {
    s().tag_view == VIEW_COMPUTER && cache().lock().unwrap().generation == generation
}

pub fn label(key: &str) -> String {
    tr(key)
}

pub fn bytes(n: u64) -> String {
    format_bytes(n, idioma::current() == idioma::FR, idioma::pt())
}

fn format_bytes(n: u64, fr: bool, pt: bool) -> String {
    let units = if fr { ["o", "Ko", "Mo", "Go", "To", "Po", "Eo"] } else { ["B", "KB", "MB", "GB", "TB", "PB", "EB"] };
    let mut number = n as f64;
    let mut unit = 0;
    while (number >= 1000.0 || (unit > 0 && number >= 999.5)) && unit < units.len() - 1 {
        number /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        return format!("{n} {}", units[unit]);
    }
    let text = if number >= 100.0 { format!("{number:.0}") } else { format!("{number:.1}") };
    let mut text = text.strip_suffix(".0").unwrap_or(&text).to_owned();
    if fr || pt {
        text = text.replace('.', ",");
    }
    format!("{text} {}", units[unit])
}

pub fn space_summary(space: Space) -> String {
    cf!(tr("%ls disponíveis de %ls"), bytes(space.free), bytes(space.total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_and_low_space_share_the_same_values() {
        let space = Space::new(1_000, 99).unwrap();
        assert_eq!(space.used(), 901);
        assert_eq!(space.percent(), 90);
        assert!(space.low());
        assert!(!Space::new(1_000_000_000_000, 60_000_000_000).unwrap().low());
        assert!(Space::new(1_000_000_000_000, 49_999_999_999).unwrap().low());
        assert!(!Space::new(1_000_000_000_000, 50_000_000_000).unwrap().low());
        assert!(!Space::new(100_000_000_000, 10_000_000_000).unwrap().low());
        assert!(!Space::new(1_000, 101).unwrap().low());
        assert!(Space::new(1_000_000_000_000, 49_000_000_000).unwrap().low());
        assert!(!Space::new(1_000_000_000_000, 50_000_000_000).unwrap().low());
        assert!(Space::new(100_000_000_000, 9_000_000_000).unwrap().low());
        assert!(!Space::new(200_000_000_000, 10_000_000_000).unwrap().low());
    }

    #[test]
    fn invalid_and_quota_limited_capacity_are_safe() {
        assert!(Space::new(0, 1).is_none());
        assert_eq!(Space::new(100, 120).unwrap().used(), 0);
    }

    #[test]
    fn sorting_uses_numeric_values_and_leaves_unavailable_volumes_last() {
        let large = Space::new(u64::MAX, u64::MAX / 2);
        let small = Space::new(u64::MAX / 4, u64::MAX / 12);
        assert_eq!(compare_space(large, small, false, false), Ordering::Less);
        assert_eq!(compare_space(large, small, true, false), Ordering::Greater);
        assert_eq!(compare_space(large, small, true, true), Ordering::Less);
        assert_eq!(compare_space(large, None, true, false), Ordering::Less);
        assert_eq!(compare_space(large, None, false, true), Ordering::Less);
    }

    #[test]
    fn windows_drive_types_keep_distinct_volume_categories() {
        assert!(VolumeKind::from_drive_type(DRIVE_FIXED) == Some(VolumeKind::Fixed));
        assert!(VolumeKind::from_drive_type(DRIVE_REMOVABLE) == Some(VolumeKind::Removable));
        assert!(VolumeKind::from_drive_type(DRIVE_REMOTE) == Some(VolumeKind::Network));
        assert!(VolumeKind::from_drive_type(DRIVE_CDROM) == Some(VolumeKind::Optical));
        assert!(VolumeKind::from_drive_type(0).is_none());
    }

    #[test]
    fn storage_labels_use_decimal_units_and_local_decimal_separators() {
        assert_eq!(format_bytes(1_000_000_000_000, true, false), "1 To");
        assert_eq!(format_bytes(999_500_000_000, true, false), "1 To");
        assert_eq!(format_bytes(668_740_000_000, true, false), "669 Go");
        assert_eq!(format_bytes(1_260_000_000, true, false), "1,3 Go");
        assert_eq!(format_bytes(999, true, false), "999 o");
        assert_eq!(format_bytes(16_400_000, false, false), "16.4 MB");
    }
}
