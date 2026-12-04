use std::collections::{BTreeMap, HashSet};
use std::ffi::{c_void, OsStr, OsString};
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr;
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GroupKind {
    Temporary,
    Browser,
    App,
}

pub struct Group {
    pub id: String,
    pub label: String,
    pub drive: String,
    pub kind: GroupKind,
    pub paths: Vec<PathBuf>,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Default)]
pub struct ScanReport {
    pub groups: Vec<Group>,
    pub recycle_bins: Vec<RecycleBin>,
    folders: Vec<Folder>,
}

#[derive(Default)]
pub struct CleanupReport {
    pub deleted_files: u64,
    pub deleted_bytes: u64,
    pub skipped_files: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecycleBin {
    pub drive: String,
    pub files: u64,
    pub bytes: u64,
    volume: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RecycleOutcome {
    Emptied,
    Changed(Option<RecycleBin>),
    Cancelled,
    Unavailable,
}

#[derive(Clone, Copy)]
enum Content {
    Temp,
    Chromium,
    Firefox,
}

struct Folder {
    path: PathBuf,
    id: String,
    identity: Identity,
    minimum_age: bool,
    executable: Option<String>,
    candidates: Vec<Candidate>,
}

struct Candidate {
    relative: Vec<OsString>,
    fingerprint: Fingerprint,
}

struct Fingerprint {
    info: FileInfo,
    changed: i64,
}

struct Location {
    key: &'static str,
    label: &'static str,
    kind: GroupKind,
    content: Content,
    path: PathBuf,
}

fn location(
    out: &mut Vec<Location>,
    key: &'static str,
    label: &'static str,
    kind: GroupKind,
    content: Content,
    path: PathBuf,
) {
    out.push(Location {
        key,
        label,
        kind,
        content,
        path,
    });
}

fn chromium_locations(
    out: &mut Vec<Location>,
    root: &Path,
    key: &'static str,
    label: &'static str,
    kind: GroupKind,
) {
    for subdir in [
        "Cache/Cache_Data",
        "Code Cache/js",
        "Code Cache/wasm",
        "GPUCache",
    ] {
        location(out, key, label, kind, Content::Chromium, root.join(subdir));
    }
}

fn child_directories(path: &Path) -> Vec<OsString> {
    let Some((_parents, directory)) = open_path(path) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    directory.entries(|entry, attributes| {
        if attributes & (DIRECTORY | REPARSE) == DIRECTORY {
            names.push(entry);
        }
    });
    names
}

fn locations() -> Vec<Location> {
    let mut out = Vec::new();
    if let Some(local) = known_folder(&LOCAL_APP_DATA) {
        location(
            &mut out,
            "temp",
            "Fichiers temporaires",
            GroupKind::Temporary,
            Content::Temp,
            local.join("Temp"),
        );
        for (root, key, label) in [
            ("Google/Chrome/User Data", "chrome", "Google Chrome"),
            (
                "Google/Chrome Beta/User Data",
                "chrome-beta",
                "Google Chrome Beta",
            ),
            (
                "Google/Chrome Dev/User Data",
                "chrome-dev",
                "Google Chrome Dev",
            ),
            (
                "Google/Chrome SxS/User Data",
                "chrome-canary",
                "Google Chrome Canary",
            ),
            ("Microsoft/Edge/User Data", "edge", "Microsoft Edge"),
            ("BraveSoftware/Brave-Browser/User Data", "brave", "Brave"),
            ("Chromium/User Data", "chromium", "Chromium"),
            ("Vivaldi/User Data", "vivaldi", "Vivaldi"),
        ] {
            let root = local.join(root);
            for profile in child_directories(&root) {
                let name = profile.to_string_lossy();
                if matches!(name.as_ref(), "Default" | "Guest Profile")
                    || name.strip_prefix("Profile ").is_some_and(|number| {
                        !number.is_empty() && number.bytes().all(|c| c.is_ascii_digit())
                    })
                {
                    chromium_locations(
                        &mut out,
                        &root.join(profile),
                        key,
                        label,
                        GroupKind::Browser,
                    );
                }
            }
        }
        let firefox = local.join("Mozilla/Firefox/Profiles");
        for profile in child_directories(&firefox) {
            location(
                &mut out,
                "firefox",
                "Mozilla Firefox",
                GroupKind::Browser,
                Content::Firefox,
                firefox.join(profile).join("cache2/entries"),
            );
        }
    }
    if let Some(roaming) = known_folder(&ROAMING_APP_DATA) {
        for (folder, key, label) in [
            ("discord", "discord", "Discord"),
            ("discordptb", "discord-ptb", "Discord PTB"),
            ("discordcanary", "discord-canary", "Discord Canary"),
        ] {
            chromium_locations(&mut out, &roaming.join(folder), key, label, GroupKind::App);
            location(
                &mut out,
                key,
                label,
                GroupKind::App,
                Content::Chromium,
                roaming.join(folder).join("Cache"),
            );
        }
    }
    out
}

pub fn scan() -> ScanReport {
    let mut report = scan_locations(locations());
    let drives = unsafe { GetLogicalDrives() };
    report.recycle_bins = (b'A'..=b'Z')
        .filter(|letter| drives & (1 << (letter - b'A')) != 0)
        .filter_map(|letter| query_recycle_bin(&format!("{}:", char::from(letter))))
        .collect();
    report
}

fn volume_root(drive: &str) -> Option<[u16; 4]> {
    let letter = match drive.as_bytes() {
        [letter, b':'] | [letter, b':', b'\\'] if letter.is_ascii_alphabetic() => {
            letter.to_ascii_uppercase()
        }
        _ => return None,
    };
    Some([u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0])
}

#[cfg_attr(target_arch = "x86", repr(C, packed(1)))]
#[cfg_attr(not(target_arch = "x86"), repr(C))]
struct RecycleInfo {
    size: u32,
    bytes: i64,
    files: i64,
}

pub fn query_recycle_bin(drive: &str) -> Option<RecycleBin> {
    let root = volume_root(drive)?;
    if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3) {
        return None;
    }
    let mut volume = [0u16; 64];
    if unsafe {
        GetVolumeNameForVolumeMountPointW(root.as_ptr(), volume.as_mut_ptr(), volume.len() as u32)
    } == 0
    {
        return None;
    }
    let mut info = RecycleInfo {
        size: size_of::<RecycleInfo>() as u32,
        bytes: 0,
        files: 0,
    };
    if unsafe { SHQueryRecycleBinW(root.as_ptr(), &mut info) } != 0 {
        return None;
    }
    let len = volume.iter().position(|&c| c == 0)?;
    Some(RecycleBin {
        drive: String::from_utf16_lossy(&root[..2]),
        files: u64::try_from(info.files).ok()?,
        bytes: u64::try_from(info.bytes).ok()?,
        volume: String::from_utf16_lossy(&volume[..len]),
    })
}

pub fn empty_recycle_bin(owner: isize, expected: &RecycleBin) -> RecycleOutcome {
    let Some(root) = volume_root(&expected.drive) else {
        return RecycleOutcome::Unavailable;
    };
    if owner == 0 {
        return RecycleOutcome::Unavailable;
    }
    empty_checked(expected, query_recycle_bin(&expected.drive), || {
        // Keep Windows' confirmation enabled. The confirmation covers the bin contents
        // at the time Windows performs the operation, including concurrent additions.
        unsafe { SHEmptyRecycleBinW(owner as RawHandle, root.as_ptr(), 0) }
    })
}

fn empty_checked(
    expected: &RecycleBin,
    current: Option<RecycleBin>,
    empty: impl FnOnce() -> i32,
) -> RecycleOutcome {
    if current.as_ref() != Some(expected) {
        return RecycleOutcome::Changed(current);
    }
    if expected.files == 0 {
        return RecycleOutcome::Unavailable;
    }
    match empty() as u32 {
        0 => RecycleOutcome::Emptied,
        0x8000_4004 | 0x8007_04c7 => RecycleOutcome::Cancelled, // E_ABORT or ERROR_CANCELLED
        _ => RecycleOutcome::Unavailable,
    }
}

fn scan_locations(locations: Vec<Location>) -> ScanReport {
    let cutoff = temp_cutoff();
    let mut folders = Vec::new();
    let mut groups = BTreeMap::<_, Group>::new();
    let mut seen = HashSet::new();
    for location in locations {
        let Some((_parents, directory)) = open_path(&location.path) else {
            continue;
        };
        let Some(info) = directory.info() else {
            continue;
        };
        if !seen.insert(info.identity()) {
            continue;
        }
        let mut candidates = Vec::new();
        inspect_directory(
            &directory,
            location.content,
            cutoff,
            &mut Vec::new(),
            &mut candidates,
        );
        if candidates.is_empty() {
            continue;
        }
        let drive = location.path.as_os_str().to_string_lossy()[..2].to_ascii_uppercase();
        let id = format!("{}-{drive}", location.key);
        let group = groups.entry(id.clone()).or_insert_with(|| Group {
            id: id.clone(),
            label: location.label.to_owned(),
            drive,
            kind: location.kind,
            paths: Vec::new(),
            files: 0,
            bytes: 0,
        });
        group.paths.push(location.path.clone());
        group.files += candidates.len() as u64;
        group.bytes += candidates
            .iter()
            .map(|file| file.fingerprint.info.bytes())
            .sum::<u64>();
        folders.push(Folder {
            path: location.path,
            id,
            identity: info.identity(),
            minimum_age: matches!(location.content, Content::Temp),
            executable: match location.key {
                "chrome" | "chrome-beta" | "chrome-dev" | "chrome-canary" => Some("chrome.exe"),
                "edge" => Some("msedge.exe"),
                "brave" => Some("brave.exe"),
                "chromium" => Some("chrome.exe"),
                "vivaldi" => Some("vivaldi.exe"),
                "firefox" => Some("firefox.exe"),
                "discord" => Some("discord.exe"),
                "discord-ptb" => Some("discordptb.exe"),
                "discord-canary" => Some("discordcanary.exe"),
                _ => None,
            }
            .map(str::to_owned),
            candidates,
        });
    }
    ScanReport {
        groups: groups.into_values().collect(),
        recycle_bins: Vec::new(),
        folders,
    }
}

fn inspect_directory(
    directory: &Handle,
    content: Content,
    cutoff: u64,
    relative: &mut Vec<OsString>,
    candidates: &mut Vec<Candidate>,
) {
    directory.entries(|name, attributes| {
        if attributes & REPARSE != 0 {
            return;
        }
        if attributes & DIRECTORY != 0 {
            let visit = match content {
                Content::Temp => relative.len() < 12,
                Content::Chromium => relative.is_empty() && name == "index-dir",
                Content::Firefox => false,
            };
            if visit {
                if let Some(child) = directory.open(&name, Open::Directory) {
                    relative.push(name);
                    inspect_directory(&child, content, cutoff, relative, candidates);
                    relative.pop();
                }
            }
            return;
        }
        if !content.accepts(&name) {
            return;
        }
        let Some(fingerprint) = directory
            .open(&name, Open::Scan)
            .and_then(|file| file.fingerprint())
        else {
            return;
        };
        if matches!(content, Content::Temp) && !fingerprint.info.older_than(cutoff) {
            return;
        }
        relative.push(name);
        candidates.push(Candidate {
            relative: relative.clone(),
            fingerprint,
        });
        relative.pop();
    });
}

impl Content {
    fn accepts(self, name: &OsStr) -> bool {
        let Some(name) = name.to_str() else {
            return false;
        };
        match self {
            Self::Temp => Path::new(name)
                .extension()
                .and_then(OsStr::to_str)
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("tmp") || ext.eq_ignore_ascii_case("temp")
                }),
            Self::Firefox => name.len() == 40 && name.bytes().all(|c| c.is_ascii_hexdigit()),
            Self::Chromium => {
                name.strip_prefix("data_")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
                    || name
                        .strip_prefix("f_")
                        .is_some_and(|n| n.len() == 6 && n.bytes().all(|c| c.is_ascii_hexdigit()))
                    || name.split_once('_').is_some_and(|(key, part)| {
                        key.len() == 16
                            && key.bytes().all(|c| c.is_ascii_hexdigit())
                            && !part.is_empty()
                            && part.bytes().all(|c| c.is_ascii_digit())
                    })
            }
        }
    }
}

pub fn clean(scan: &ScanReport, selected: &HashSet<String>) -> CleanupReport {
    let mut report = CleanupReport::default();
    let cutoff = temp_cutoff();
    for folder in scan
        .folders
        .iter()
        .filter(|folder| selected.contains(&folder.id))
    {
        if folder.executable.as_deref().is_some_and(|executable| {
            running_executables().is_none_or(|running| running.contains(executable))
        }) {
            report.skipped_files += folder.candidates.len() as u64;
            continue;
        }
        let opened = open_path(&folder.path).filter(|(_, directory)| {
            directory
                .info()
                .is_some_and(|info| info.identity() == folder.identity)
        });
        let Some((_parents, directory)) = opened else {
            report.skipped_files += folder.candidates.len() as u64;
            continue;
        };
        let cutoff = folder.minimum_age.then_some(cutoff);
        for candidate in &folder.candidates {
            if delete_candidate(
                &directory,
                &candidate.relative,
                &candidate.fingerprint,
                cutoff,
            ) {
                report.deleted_files += 1;
                report.deleted_bytes += candidate.fingerprint.info.bytes();
            } else {
                report.skipped_files += 1;
            }
        }
    }
    report
}

fn delete_candidate(
    directory: &Handle,
    path: &[OsString],
    expected: &Fingerprint,
    cutoff: Option<u64>,
) -> bool {
    let Some((name, further)) = path.split_first() else {
        return false;
    };
    if !further.is_empty() {
        return directory
            .open(name, Open::Directory)
            .is_some_and(|child| delete_candidate(&child, further, expected, cutoff));
    }
    let Some(file) = directory.open(name, Open::Delete) else {
        return false;
    };
    let Some(actual) = file.fingerprint() else {
        return false;
    };
    if actual.info != expected.info
        || actual.changed != expected.changed
        || cutoff.is_some_and(|cutoff| !actual.info.older_than(cutoff))
    {
        return false;
    }
    let delete: u8 = 1;
    unsafe { SetFileInformationByHandle(file.0, 4, (&delete as *const u8).cast(), 1) != 0 }
}

fn open_path(path: &Path) -> Option<(Vec<Handle>, Handle)> {
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return None;
    };
    if parts.next()? != Component::RootDir {
        return None;
    }
    let mut current = Handle::drive(letter)?;
    let mut parents = Vec::new();
    for part in parts {
        let Component::Normal(name) = part else {
            return None;
        };
        let next = current.open(name, Open::Directory)?;
        parents.push(current);
        current = next;
    }
    Some((parents, current))
}

fn windows_time(time: SystemTime) -> u64 {
    const UNIX_EPOCH_FILETIME: u64 = 116_444_736_000_000_000;
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |time| {
            UNIX_EPOCH_FILETIME.saturating_add((time.as_nanos() / 100) as u64)
        })
}

fn temp_cutoff() -> u64 {
    SystemTime::now()
        .checked_sub(Duration::from_secs(7 * 24 * 3600))
        .map_or(0, windows_time)
}

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    id: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    executable: [u16; 260],
}

fn running_executables() -> Option<HashSet<String>> {
    let raw = unsafe { CreateToolhelp32Snapshot(2, 0) }; // TH32CS_SNAPPROCESS
    if raw as isize == -1 {
        return None;
    }
    let snapshot = Handle(raw);
    let mut entry: ProcessEntry = unsafe { std::mem::zeroed() };
    entry.size = size_of::<ProcessEntry>() as u32;
    if unsafe { Process32FirstW(snapshot.0, &mut entry) } == 0 {
        return None;
    }
    let mut running = HashSet::new();
    loop {
        let length = entry
            .executable
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.executable.len());
        running.insert(String::from_utf16_lossy(&entry.executable[..length]).to_ascii_lowercase());
        if unsafe { Process32NextW(snapshot.0, &mut entry) } == 0 {
            return (unsafe { GetLastError() } == 18).then_some(running); // ERROR_NO_MORE_FILES
        }
    }
}

const DIRECTORY: u32 = 0x10;
const REPARSE: u32 = 0x400;
const READ_ONLY: u32 = 0x1;
const SYNCHRONIZE: u32 = 0x0010_0000;
const LIST_DIRECTORY: u32 = 1;
const READ_ATTRIBUTES: u32 = 0x80;
const DELETE: u32 = 0x0001_0000;
const SHARE_READ: u32 = 1;
const SHARE_WRITE: u32 = 2;
const SHARE_DELETE: u32 = 4;

type RawHandle = *mut c_void;

struct Handle(RawHandle);

enum Open {
    Directory,
    Scan,
    Delete,
}

impl Handle {
    fn drive(letter: u8) -> Option<Self> {
        let name = [letter as u16, b':' as u16, b'\\' as u16, 0];
        if !matches!(unsafe { GetDriveTypeW(name.as_ptr()) }, 2 | 3) {
            return None;
        }
        let raw = unsafe {
            CreateFileW(
                name.as_ptr(),
                LIST_DIRECTORY | READ_ATTRIBUTES | SYNCHRONIZE,
                SHARE_READ | SHARE_WRITE,
                ptr::null_mut(),
                3,           // OPEN_EXISTING
                0x0220_0000, // FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
                ptr::null_mut(),
            )
        };
        if raw as isize == -1 {
            return None;
        }
        let handle = Self(raw);
        (handle.info()?.attributes & (DIRECTORY | REPARSE) == DIRECTORY).then_some(handle)
    }

    fn open(&self, name: &OsStr, mode: Open) -> Option<Self> {
        let (access, share, options, expected) = match mode {
            Open::Directory => (LIST_DIRECTORY, SHARE_READ | SHARE_WRITE, 0x1, DIRECTORY),
            Open::Scan => (0, SHARE_READ | SHARE_WRITE | SHARE_DELETE, 0x40, 0),
            Open::Delete => (DELETE, 0, 0x40, 0),
        };
        let mut name: Vec<_> = name.encode_wide().collect();
        if !safe_component(&name) {
            return None;
        }
        let length = u16::try_from(name.len().checked_mul(2)?).ok()?;
        let mut unicode = UnicodeString {
            length,
            capacity: length,
            buffer: name.as_mut_ptr(),
        };
        let mut attributes = ObjectAttributes {
            length: size_of::<ObjectAttributes>() as u32,
            root: self.0,
            name: &mut unicode,
            flags: 0x40, // OBJ_CASE_INSENSITIVE
            security: ptr::null_mut(),
            quality: ptr::null_mut(),
        };
        let mut status = IoStatus {
            status: 0,
            information: 0,
        };
        let mut raw = ptr::null_mut();
        // Resolve exactly one component relative to an open directory. In particular,
        // no ancestor is looked up again by name between validation and deletion.
        let result = unsafe {
            NtCreateFile(
                &mut raw,
                access | READ_ATTRIBUTES | SYNCHRONIZE,
                &mut attributes,
                &mut status,
                ptr::null_mut(),
                0,
                share,
                1,                     // FILE_OPEN
                0x0020_0020 | options, // FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT
                ptr::null_mut(),
                0,
            )
        };
        if result < 0 || raw.is_null() {
            return None;
        }
        let handle = Self(raw);
        (handle.info()?.attributes & (DIRECTORY | REPARSE) == expected).then_some(handle)
    }

    fn info(&self) -> Option<FileInfo> {
        let mut info = FileInfo::default();
        let ok = unsafe { GetFileInformationByHandle(self.0, &mut info) };
        (ok != 0).then_some(info)
    }

    fn fingerprint(&self) -> Option<Fingerprint> {
        let info = self.info()?;
        if !info.deletable() {
            return None;
        }
        let mut basic = BasicInfo::default();
        let ok = unsafe {
            GetFileInformationByHandleEx(
                self.0,
                0,
                (&mut basic as *mut BasicInfo).cast(),
                size_of::<BasicInfo>() as u32,
            )
        };
        (ok != 0 && basic.changed != 0).then_some(Fingerprint {
            info,
            changed: basic.changed,
        })
    }

    fn entries(&self, mut visit: impl FnMut(OsString, u32)) {
        // FILE_ID_BOTH_DIR_INFO records are aligned to eight bytes.
        let mut aligned = Box::new([0_u64; 4096]);
        let bytes = unsafe {
            std::slice::from_raw_parts_mut(
                aligned.as_mut_ptr().cast::<u8>(),
                size_of_val(&*aligned),
            )
        };
        const NAME_OFFSET: usize = 104;
        loop {
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    self.0,
                    10,
                    bytes.as_mut_ptr().cast(),
                    bytes.len() as u32,
                )
            };
            if ok == 0 {
                break;
            }
            let mut offset = 0;
            while let Some(record) = bytes.get(offset..) {
                if record.len() < NAME_OFFSET {
                    break;
                }
                let next = word(record, 0) as usize;
                let attributes = word(record, 56);
                let length = word(record, 60) as usize;
                if length % 2 == 0 {
                    if let Some(name) = record.get(NAME_OFFSET..NAME_OFFSET + length) {
                        let name: Vec<_> = name
                            .chunks_exact(2)
                            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                            .collect();
                        if safe_component(&name) {
                            visit(OsString::from_wide(&name), attributes);
                        }
                    }
                }
                if next < NAME_OFFSET || next > record.len() {
                    break;
                }
                offset += next;
            }
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn safe_component(name: &[u16]) -> bool {
    !name.is_empty()
        && name != [46]
        && name != [46, 46]
        && !name.iter().any(|c| matches!(c, 0 | 47 | 58 | 92))
}

fn word(record: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(record[offset..offset + 4].try_into().unwrap())
}

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct FileTime(u32, u32);

impl FileTime {
    fn ticks(self) -> u64 {
        u64::from(self.0) | (u64::from(self.1) << 32)
    }
}

#[repr(C)]
#[derive(Default)]
struct BasicInfo {
    created: i64,
    accessed: i64,
    modified: i64,
    changed: i64,
    attributes: u32,
}

#[repr(C)]
#[derive(Default)]
struct FileInfo {
    attributes: u32,
    created: FileTime,
    accessed: FileTime,
    modified: FileTime,
    volume: u32,
    size_high: u32,
    size_low: u32,
    links: u32,
    index_high: u32,
    index_low: u32,
}

#[derive(PartialEq, Eq, Hash)]
struct Identity(u32, u32, u32);

impl FileInfo {
    fn identity(&self) -> Identity {
        Identity(self.volume, self.index_high, self.index_low)
    }

    fn bytes(&self) -> u64 {
        u64::from(self.size_low) | (u64::from(self.size_high) << 32)
    }

    fn deletable(&self) -> bool {
        self.attributes & (DIRECTORY | REPARSE | READ_ONLY) == 0
            && self.links == 1
            && (self.index_high != 0 || self.index_low != 0)
    }

    fn older_than(&self, cutoff: u64) -> bool {
        self.created.ticks() != 0
            && self.modified.ticks() != 0
            && self
                .created
                .ticks()
                .max(self.modified.ticks())
                .max(self.accessed.ticks())
                < cutoff
    }
}

impl PartialEq for FileInfo {
    fn eq(&self, other: &Self) -> bool {
        self.deletable()
            && other.deletable()
            && self.identity() == other.identity()
            && self.attributes == other.attributes
            && self.bytes() == other.bytes()
            && self.created == other.created
            && self.modified == other.modified
    }
}

#[repr(C)]
struct UnicodeString {
    length: u16,
    capacity: u16,
    buffer: *mut u16,
}

#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root: RawHandle,
    name: *mut UnicodeString,
    flags: u32,
    security: *mut c_void,
    quality: *mut c_void,
}

#[repr(C)]
struct IoStatus {
    status: usize,
    information: usize,
}

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

const LOCAL_APP_DATA: Guid = Guid(
    0xf1b32785,
    0x6fba,
    0x4fcf,
    [0x9d, 0x55, 0x7b, 0x8e, 0x7f, 0x15, 0x70, 0x91],
);
const ROAMING_APP_DATA: Guid = Guid(
    0x3eb685db,
    0x65f9,
    0x4cf6,
    [0xa0, 0x3a, 0xe3, 0xef, 0x65, 0x72, 0x9f, 0x3d],
);

fn known_folder(id: &Guid) -> Option<PathBuf> {
    let mut raw = ptr::null_mut();
    let status = unsafe { SHGetKnownFolderPath(id, 0x4000, ptr::null_mut(), &mut raw) };
    if raw.is_null() {
        return None;
    }
    let path = (status >= 0).then(|| unsafe {
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(raw, len)))
    });
    unsafe {
        CoTaskMemFree(raw.cast());
    }
    path
}

#[link(name = "ntdll")]
extern "system" {
    fn NtCreateFile(
        file: *mut RawHandle,
        access: u32,
        attributes: *mut ObjectAttributes,
        status: *mut IoStatus,
        allocation: *mut i64,
        file_attributes: u32,
        share: u32,
        disposition: u32,
        options: u32,
        extra: *mut c_void,
        extra_length: u32,
    ) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateFileW(
        path: *const u16,
        access: u32,
        share: u32,
        security: *mut c_void,
        disposition: u32,
        flags: u32,
        template: RawHandle,
    ) -> RawHandle;
    fn GetDriveTypeW(path: *const u16) -> u32;
    fn GetLogicalDrives() -> u32;
    fn GetVolumeNameForVolumeMountPointW(root: *const u16, volume: *mut u16, size: u32) -> i32;
    fn CloseHandle(file: RawHandle) -> i32;
    fn GetFileInformationByHandle(file: RawHandle, info: *mut FileInfo) -> i32;
    fn GetFileInformationByHandleEx(
        file: RawHandle,
        class: i32,
        info: *mut c_void,
        size: u32,
    ) -> i32;
    fn SetFileInformationByHandle(
        file: RawHandle,
        class: i32,
        info: *const c_void,
        size: u32,
    ) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> RawHandle;
    fn Process32FirstW(snapshot: RawHandle, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: RawHandle, entry: *mut ProcessEntry) -> i32;
    fn GetLastError() -> u32;
}

#[link(name = "shell32")]
extern "system" {
    fn SHGetKnownFolderPath(
        id: *const Guid,
        flags: u32,
        token: RawHandle,
        path: *mut *mut u16,
    ) -> i32;
    fn SHQueryRecycleBinW(root: *const u16, info: *mut RecycleInfo) -> i32;
    fn SHEmptyRecycleBinW(owner: RawHandle, root: *const u16, flags: u32) -> i32;
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(ptr: *mut c_void);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File, OpenOptions};
    use std::os::windows::io::AsRawHandle;
    use std::process::Command;
    use std::time::UNIX_EPOCH;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root =
                std::env::temp_dir().join(format!("wacos-cleanup-{}-{nonce}", std::process::id()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn cache(&self, name: &str, key: &'static str) -> Location {
            Location {
                key,
                label: key,
                kind: GroupKind::Browser,
                content: Content::Chromium,
                path: self.0.join(name),
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn recycle_bin_changes_require_a_new_confirmation() {
        let expected = RecycleBin {
            drive: "D:".into(),
            files: 2,
            bytes: 42,
            volume: "volume-id".into(),
        };
        assert_eq!(volume_root("d:\\"), Some([68, 58, 92, 0]));
        assert_eq!(volume_root("D:\\folder"), None);
        assert_eq!(volume_root("\\\\server\\share"), None);
        let changed = RecycleBin {
            files: 3,
            ..expected.clone()
        };
        assert_eq!(
            empty_checked(&expected, Some(changed.clone()), || panic!(
                "stale estimate"
            )),
            RecycleOutcome::Changed(Some(changed)),
        );
        let replaced = RecycleBin {
            volume: "other-volume".into(),
            ..expected.clone()
        };
        assert_eq!(
            empty_checked(&expected, Some(replaced.clone()), || panic!(
                "replaced drive"
            )),
            RecycleOutcome::Changed(Some(replaced)),
        );
        assert_eq!(
            empty_checked(&expected, None, || panic!("unavailable drive")),
            RecycleOutcome::Changed(None),
        );
        let empty = RecycleBin {
            files: 0,
            bytes: 0,
            ..expected.clone()
        };
        assert_eq!(
            empty_checked(&empty, Some(empty.clone()), || panic!("empty bin")),
            RecycleOutcome::Unavailable,
        );
        assert_eq!(
            empty_checked(&expected, Some(expected.clone()), || 0x8007_04c7_u32 as i32),
            RecycleOutcome::Cancelled,
        );
        assert_eq!(
            empty_checked(&expected, Some(expected.clone()), || 0),
            RecycleOutcome::Emptied,
        );
    }

    #[test]
    fn selected_cache_does_not_clean_data_files_outside_the_snapshot() {
        let fixture = Fixture::new();
        let cache = fixture.0.join("selected");
        let other = fixture.0.join("unselected");
        fs::create_dir(&cache).unwrap();
        fs::create_dir(&other).unwrap();
        for file in [
            "f_000001",
            "f_000002",
            "f_000003",
            "f_000004",
            "f_000005",
            "Cookies",
            "index",
            "personal.txt",
        ] {
            fs::write(cache.join(file), "cache").unwrap();
        }
        fs::hard_link(cache.join("f_000005"), fixture.0.join("personal.txt")).unwrap();
        fs::write(other.join("f_000001"), "other").unwrap();
        let report = scan_locations(vec![
            fixture.cache("selected", "a"),
            fixture.cache("unselected", "b"),
        ]);
        assert_eq!(report.groups.len(), 2);
        assert_eq!(report.groups[0].files, 4);
        assert_eq!(report.groups[0].bytes, 20);
        fs::remove_file(cache.join("f_000002")).unwrap();
        fs::write(cache.join("f_000002"), "new").unwrap();
        fs::write(cache.join("f_000003"), "change after scan").unwrap();
        fs::write(cache.join("f_000006"), "new").unwrap();
        let locked = OpenOptions::new()
            .read(true)
            .open(cache.join("f_000004"))
            .unwrap();
        let selected = HashSet::from([report.groups[0].id.clone()]);
        let result = clean(&report, &selected);
        assert_eq!(result.deleted_files, 1);
        assert_eq!(result.deleted_bytes, 5);
        assert_eq!(result.skipped_files, 3);
        assert!(!cache.join("f_000001").exists());
        for file in [
            "f_000002",
            "f_000003",
            "f_000004",
            "f_000005",
            "f_000006",
            "Cookies",
            "index",
            "personal.txt",
        ] {
            assert!(cache.join(file).exists(), "{file}");
        }
        assert!(other.join("f_000001").exists());
        drop(locked);
    }

    #[test]
    fn running_app_and_replaced_cache_root_are_skipped() {
        let fixture = Fixture::new();
        let cache = fixture.0.join("cache");
        fs::create_dir(&cache).unwrap();
        fs::write(cache.join("f_000001"), "cache").unwrap();
        let mut report = scan_locations(vec![fixture.cache("cache", "a")]);
        let current = std::env::current_exe().unwrap();
        report.folders[0].executable = Some(
            current
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_ascii_lowercase(),
        );
        assert!(running_executables()
            .unwrap()
            .contains(report.folders[0].executable.as_deref().unwrap()));
        let selected = HashSet::from([report.groups[0].id.clone()]);
        assert_eq!(clean(&report, &selected).skipped_files, 1);
        assert!(cache.join("f_000001").exists());
        report.folders[0].executable = None;
        fs::rename(&cache, fixture.0.join("moved")).unwrap();
        fs::create_dir(&cache).unwrap();
        fs::write(cache.join("f_000001"), "cache").unwrap();
        assert_eq!(clean(&report, &selected).skipped_files, 1);
        assert!(cache.join("f_000001").exists());
    }

    #[test]
    fn temporary_files_require_age_and_junctions_are_never_followed() {
        let fixture = Fixture::new();
        let cache = fixture.0.join("Temp");
        let outside = fixture.0.join("outside");
        fs::create_dir(&cache).unwrap();
        fs::create_dir(&outside).unwrap();
        let cutoff = temp_cutoff();
        let old = cutoff - 24 * 3600 * 10_000_000;
        let old = FileTime(old as u32, (old >> 32) as u32);
        for name in ["aged.tmp", "aged.txt", "accessed-later.temp"] {
            let file = File::create(cache.join(name)).unwrap();
            assert_ne!(
                unsafe { SetFileTime(file.as_raw_handle(), &old, &old, &old) },
                0
            );
        }
        let file = File::create(outside.join("outside.tmp")).unwrap();
        assert_ne!(
            unsafe { SetFileTime(file.as_raw_handle(), &old, &old, &old) },
            0
        );
        drop(file);
        fs::write(cache.join("recent.tmp"), "fresh").unwrap();
        let junction = cache.join("junction");
        let status = Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(
            status.status.success(),
            "{}",
            String::from_utf8_lossy(&status.stderr)
        );
        let report = scan_locations(vec![Location {
            key: "temp",
            label: "temp",
            kind: GroupKind::Temporary,
            content: Content::Temp,
            path: cache.clone(),
        }]);
        assert!(open_path(&junction).is_none());
        assert_eq!(report.groups[0].files, 2);
        let file = OpenOptions::new()
            .write(true)
            .open(cache.join("accessed-later.temp"))
            .unwrap();
        assert_ne!(
            unsafe {
                let now = windows_time(SystemTime::now());
                let now = FileTime(now as u32, (now >> 32) as u32);
                SetFileTime(file.as_raw_handle(), ptr::null(), &now, ptr::null())
            },
            0
        );
        drop(file);
        let result = clean(&report, &HashSet::from([report.groups[0].id.clone()]));
        assert_eq!(result.deleted_files, 1);
        assert_eq!(result.skipped_files, 1);
        assert!(!cache.join("aged.tmp").exists());
        assert!(cache.join("aged.txt").exists());
        assert!(cache.join("accessed-later.temp").exists());
        assert!(cache.join("recent.tmp").exists());
        assert!(outside.join("outside.tmp").exists());
        fs::remove_dir(&junction).unwrap();
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn SetFileTime(
            file: RawHandle,
            created: *const FileTime,
            accessed: *const FileTime,
            modified: *const FileTime,
        ) -> i32;
    }
}
