use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::{c_void, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use comum::windows::core::PCWSTR;
use comum::windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, GENERIC_READ, HANDLE,
};
use comum::windows::Win32::Storage::FileSystem::*;
use comum::windows::Win32::System::Diagnostics::Debug::{
    SetThreadErrorMode, SEM_FAILCRITICALERRORS, THREAD_ERROR_MODE,
};
use comum::windows::Win32::System::Ioctl::{
    FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL, READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0,
    USN_REASON_BASIC_INFO_CHANGE, USN_REASON_DATA_EXTEND, USN_REASON_DATA_TRUNCATION,
    USN_REASON_HARD_LINK_CHANGE, USN_REASON_REPARSE_POINT_CHANGE,
};
use comum::windows::Win32::System::IO::DeviceIoControl;

const MAGIC: [u8; 8] = *b"WACDSK03";
const DISPLAY_LIMIT: usize = 256;
const LIVE_LIMIT: usize = 48;
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const SKIP_ATTRIBUTES: u32 = FILE_ATTRIBUTE_REPARSE_POINT.0
    | FILE_ATTRIBUTE_OFFLINE.0
    | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;

#[derive(Clone, Debug)]
pub struct Volume {
    pub id: String,
    pub root: PathBuf,
    pub label: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub connected: bool,
}

#[derive(Clone, Debug)]
pub struct FolderSize {
    pub path: PathBuf,
    pub bytes: u64,
}

#[derive(Clone, Debug)]
pub struct FolderChange {
    pub path: PathBuf,
    pub previous_bytes: u64,
    pub current_bytes: u64,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub scanned_at: u64,
    pub folders: Vec<FolderSize>,
    pub skipped: u64,
}

#[derive(Debug)]
pub struct ScanProgress {
    pub visited: u64,
    pub skipped: u64,
    pub folders: Vec<FolderSize>,
    pub incremental: bool,
}

#[derive(Debug)]
pub struct ScanResult {
    pub snapshot: Snapshot,
    pub changes: Vec<FolderChange>,
    pub previous_scan_at: Option<u64>,
    pub completed: bool,
    pub save_error: Option<String>,
    pub incremental: bool,
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn volume_info(root: PathBuf) -> Option<Volume> {
    let path = wide(&root);
    let path = PCWSTR(path.as_ptr());
    let drive_type = unsafe { GetDriveTypeW(path) };
    if !matches!(drive_type, DRIVE_REMOVABLE | DRIVE_FIXED) {
        return None;
    }
    let mut name = [0; 261];
    let mut serial = 0;
    let mut guid = [0; 80];
    let mut total_bytes = 0;
    let mut free_bytes = 0;
    let readable = unsafe {
        GetVolumeInformationW(path, Some(&mut name), Some(&mut serial), None, None, None).is_ok()
    };
    let connected = unsafe {
        GetDiskFreeSpaceExW(path, None, Some(&mut total_bytes), Some(&mut free_bytes)).is_ok()
    };
    let id = if unsafe { GetVolumeNameForVolumeMountPointW(path, &mut guid) }.is_ok() {
        let guid = display_wide(&guid);
        let guid = guid.strip_prefix(r"\\?\Volume{")?.strip_suffix("}\\")?;
        format!("{guid}-{serial:08x}")
    } else {
        format!("{}-{serial:08x}", root.to_string_lossy().chars().next()?)
    };
    let mut label = display_wide(&name);
    if label.is_empty() {
        label = root.to_string_lossy().trim_end_matches('\\').to_owned();
    }
    Some(Volume {
        id,
        root,
        label,
        total_bytes,
        free_bytes,
        connected: connected && readable,
    })
}

fn display_wide(data: &[u16]) -> String {
    let end = data
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(data.len());
    String::from_utf16_lossy(&data[..end])
}

fn storage_dir() -> io::Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|path| PathBuf::from(path).join("Shell").join("Entretien"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA"))
}

fn snapshot_path(volume: &Volume) -> io::Result<PathBuf> {
    if !valid_id(&volume.id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Identifiant du disque",
        ));
    }
    Ok(storage_dir()?.join(format!("{}.disk", volume.id)))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|c| c.is_ascii_hexdigit() || c == b'-' || c.is_ascii_uppercase())
}

pub fn volumes() -> Vec<Volume> {
    let _error_mode = NoVolumePrompts::new();
    let mask = unsafe { GetLogicalDrives() };
    let mut disks: Vec<_> = (0..26)
        .filter(|letter| mask & (1 << letter) != 0)
        .filter_map(|letter| volume_info(PathBuf::from(format!("{}:\\", (b'A' + letter) as char))))
        .collect();
    if let Ok(files) = storage_dir().and_then(fs::read_dir) {
        for entry in files.flatten() {
            if entry.path().extension().is_none_or(|ext| ext != "disk") {
                continue;
            }
            if let Ok(reader) = File::open(entry.path()) {
                if let Ok(mut saved) = read_header(&mut BufReader::new(reader)) {
                    if !disks.iter().any(|volume| volume.id == saved.id) {
                        saved.connected = false;
                        disks.push(saved);
                    }
                }
            }
        }
    }
    disks.sort_by(|a, b| {
        a.root
            .cmp(&b.root)
            .then_with(|| b.connected.cmp(&a.connected))
            .then_with(|| a.id.cmp(&b.id))
    });
    disks
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Default)]
struct Index {
    // All indexed relative paths remain available for the next comparison.
    folders: HashMap<PathBuf, u64>,
    unreadable: HashSet<PathBuf>,
    skipped_by_branch: HashMap<OsString, u64>,
    journal_cursor: Option<(u64, i64)>,
    scanned_at: u64,
    skipped: u64,
    previous_scan_at: Option<u64>,
    changes: Vec<FolderChange>,
    incremental: bool,
}

impl Index {
    fn skip(&mut self, path: &Path) {
        if let Some(name) = branch(path) {
            *self.skipped_by_branch.entry(name.to_owned()).or_default() += 1;
            self.skipped += 1;
        }
    }

    fn reuse(previous: &Self, dirty: &HashSet<OsString>) -> Self {
        let unchanged = |path: &Path| branch(path).is_some_and(|name| !dirty.contains(name));
        let skipped_by_branch: HashMap<_, _> = previous
            .skipped_by_branch
            .iter()
            .filter(|(name, _)| !dirty.contains(*name))
            .map(|(name, &count)| (name.clone(), count))
            .collect();
        Self {
            folders: previous
                .folders
                .iter()
                .filter(|(path, _)| unchanged(path))
                .map(|(path, &bytes)| (path.clone(), bytes))
                .collect(),
            unreadable: previous
                .unreadable
                .iter()
                .filter(|path| unchanged(path))
                .cloned()
                .collect(),
            skipped: skipped_by_branch.values().sum(),
            skipped_by_branch,
            ..Self::default()
        }
    }

    fn result(&self, root: &Path, completed: bool) -> ScanResult {
        let mut largest: Vec<_> = self
            .folders
            .iter()
            .filter(|(_, bytes)| **bytes != 0)
            .collect();
        let rank =
            |(a, x): &(&PathBuf, &u64), (b, y): &(&PathBuf, &u64)| y.cmp(x).then_with(|| a.cmp(b));
        if largest.len() > DISPLAY_LIMIT {
            largest.select_nth_unstable_by(DISPLAY_LIMIT, rank);
            largest.truncate(DISPLAY_LIMIT);
        }
        largest.sort_unstable_by(rank);
        ScanResult {
            snapshot: Snapshot {
                scanned_at: self.scanned_at,
                folders: largest
                    .into_iter()
                    .map(|(path, &bytes)| FolderSize {
                        path: root.join(path),
                        bytes,
                    })
                    .collect(),
                skipped: self.skipped,
            },
            changes: self
                .changes
                .iter()
                .map(|change| FolderChange {
                    path: root.join(&change.path),
                    ..change.clone()
                })
                .collect(),
            previous_scan_at: self.previous_scan_at,
            completed,
            save_error: None,
            incremental: self.incremental,
        }
    }
}

pub fn load_result(volume: &Volume) -> Option<ScanResult> {
    read_preview(&mut snapshot_reader(volume).ok()?, &volume.root).ok()
}

struct NoVolumePrompts(Option<THREAD_ERROR_MODE>);

impl NoVolumePrompts {
    fn new() -> Self {
        let mut previous = THREAD_ERROR_MODE::default();
        let result = unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, Some(&mut previous)) };
        Self(result.is_ok().then_some(previous))
    }
}

impl Drop for NoVolumePrompts {
    fn drop(&mut self) {
        if let Some(previous) = self.0 {
            let _ = unsafe { SetThreadErrorMode(previous, None) };
        }
    }
}

pub fn scan(
    volume: &Volume,
    cancel: &AtomicBool,
    progress: impl FnMut(ScanProgress),
) -> Result<ScanResult, String> {
    let _error_mode = NoVolumePrompts::new();
    if !volume.connected
        || volume_info(volume.root.clone())
            .is_none_or(|current| !current.connected || current.id != volume.id)
    {
        return Err("Le volume est indisponible.".into());
    }
    let native_root = PathBuf::from(format!(r"\\?\{}", volume.root.display()));
    let lock = scan_lock(volume);
    if lock
        .as_ref()
        .is_err_and(|error| error.raw_os_error() == Some(32))
    {
        return Err("Une analyse de ce volume est déjà en cours.".into());
    }
    let journal = Journal::open(&volume.root);
    let previous = load_index(volume).ok();
    let dirty = previous.as_ref().and_then(|previous| {
        journal
            .as_ref()?
            .dirty_branches(previous.journal_cursor?, &native_root, cancel)
    });
    let seed = dirty
        .as_ref()
        .zip(previous.as_ref())
        .map(|(dirty, previous)| Index::reuse(previous, dirty))
        .unwrap_or_default();
    let (mut index, finished) = scan_index(
        &native_root,
        &volume.root,
        cancel,
        progress,
        seed,
        dirty.as_ref(),
    )
    .map_err(|error| error.to_string())?;
    if !finished || cancel.load(Ordering::Relaxed) {
        return Ok(index.result(&volume.root, false));
    }
    if volume_info(volume.root.clone())
        .is_none_or(|current| !current.connected || current.id != volume.id)
    {
        return Err("Le volume a été déconnecté pendant l’analyse.".into());
    }
    if let Some(previous) = previous {
        index.previous_scan_at = Some(previous.scanned_at);
        index.changes = compare(&previous, &index);
    }
    // Keep the checkpoint from before the crawl so concurrent writes are examined next time.
    index.journal_cursor = journal
        .as_ref()
        .map(|journal| (journal.data.UsnJournalID, journal.data.NextUsn));
    if cancel.load(Ordering::Relaxed) {
        index.changes.clear();
        index.previous_scan_at = None;
        return Ok(index.result(&volume.root, false));
    }
    match lock.and_then(|_lock| save_index(volume, &index, cancel)) {
        Ok(true) => Ok(index.result(&volume.root, true)),
        Ok(false) => {
            index.changes.clear();
            index.previous_scan_at = None;
            Ok(index.result(&volume.root, false))
        }
        Err(error) => {
            let mut result = index.result(&volume.root, true);
            result.save_error = Some(error.to_string());
            Ok(result)
        }
    }
}

fn scan_lock(volume: &Volume) -> io::Result<File> {
    let path = snapshot_path(volume)?.with_extension("lock");
    fs::create_dir_all(path.parent().ok_or_else(invalid_snapshot)?)?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(path)
}

fn branch(path: &Path) -> Option<&std::ffi::OsStr> {
    match path.components().next()? {
        Component::Normal(name) => Some(name),
        _ => None,
    }
}

struct FileHandle(HANDLE);

impl Drop for FileHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Journal {
    volume: FileHandle,
    data: USN_JOURNAL_DATA_V0,
}

const SHARE_ALL: FILE_SHARE_MODE =
    FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0);
const OPEN_METADATA: FILE_FLAGS_AND_ATTRIBUTES = FILE_FLAGS_AND_ATTRIBUTES(
    FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_OPEN_NO_RECALL.0,
);

impl Journal {
    fn open(root: &Path) -> Option<Self> {
        let root = root.to_str()?.trim_end_matches('\\');
        let path = wide(Path::new(&format!(r"\\.\{root}")));
        let volume = FileHandle(
            unsafe {
                CreateFileW(
                    PCWSTR(path.as_ptr()),
                    GENERIC_READ.0,
                    SHARE_ALL,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAGS_AND_ATTRIBUTES(0),
                    HANDLE::default(),
                )
            }
            .ok()?,
        );
        let mut data = USN_JOURNAL_DATA_V0::default();
        let mut written = 0;
        unsafe {
            DeviceIoControl(
                volume.0,
                FSCTL_QUERY_USN_JOURNAL,
                None,
                0,
                Some((&mut data as *mut USN_JOURNAL_DATA_V0).cast()),
                std::mem::size_of_val(&data) as u32,
                Some(&mut written),
                None,
            )
        }
        .ok()?;
        (written as usize == std::mem::size_of_val(&data) && data.NextUsn >= 0)
            .then_some(Self { volume, data })
    }

    fn open_id(&self, id: u64) -> Option<FileHandle> {
        let descriptor = FILE_ID_DESCRIPTOR {
            dwSize: std::mem::size_of::<FILE_ID_DESCRIPTOR>() as u32,
            Type: FileIdType,
            Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: id as i64 },
        };
        let handle = unsafe {
            OpenFileById(
                self.volume.0,
                &descriptor,
                FILE_READ_ATTRIBUTES.0,
                SHARE_ALL,
                None,
                OPEN_METADATA,
            )
        }
        .ok()?;
        Some(FileHandle(handle))
    }

    fn dirty_branches(
        &self,
        (previous_id, previous_usn): (u64, i64),
        root: &Path,
        cancel: &AtomicBool,
    ) -> Option<HashSet<OsString>> {
        let volume = &self.data;
        if previous_id != volume.UsnJournalID
            || previous_usn < volume.FirstUsn.max(volume.LowestValidUsn)
            || previous_usn > volume.NextUsn
            || volume.NextUsn - previous_usn > 16 * 1024 * 1024
        {
            return None;
        }
        let mut dirty = HashSet::new();
        let mut parents = HashMap::new();
        let mut checked_links = HashSet::new();
        let mut path_units = vec![0; 32_768];
        let mut buffer = vec![0u8; 128 * 1024];
        let mut request = READ_USN_JOURNAL_DATA_V0 {
            StartUsn: previous_usn,
            ReasonMask: u32::MAX,
            UsnJournalID: previous_id,
            ..READ_USN_JOURNAL_DATA_V0::default()
        };
        while request.StartUsn < volume.NextUsn {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let mut written = 0;
            unsafe {
                DeviceIoControl(
                    self.volume.0,
                    FSCTL_READ_USN_JOURNAL,
                    Some((&request as *const READ_USN_JOURNAL_DATA_V0).cast()),
                    std::mem::size_of_val(&request) as u32,
                    Some(buffer.as_mut_ptr().cast()),
                    buffer.len() as u32,
                    Some(&mut written),
                    None,
                )
            }
            .ok()?;
            let mut records = buffer.get(..written as usize)?;
            let next_usn = i64::from_le_bytes(read_array(records, 0)?);
            if next_usn <= request.StartUsn {
                return None;
            }
            records = records.get(8..)?;
            while !records.is_empty() {
                let record = JournalRecord::read(&mut records)?;
                if record.usn >= volume.NextUsn {
                    break;
                }
                if cancel.load(Ordering::Relaxed) || record.id == record.parent_id {
                    return None;
                }
                if record.reason & USN_REASON_HARD_LINK_CHANGE != 0 {
                    return None;
                }
                let link_sensitive = USN_REASON_DATA_EXTEND
                    | USN_REASON_DATA_TRUNCATION
                    | USN_REASON_BASIC_INFO_CHANGE
                    | USN_REASON_REPARSE_POINT_CHANGE;
                if record.reason & link_sensitive != 0
                    && record.attributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0
                    && checked_links.insert(record.id)
                {
                    let handle = self.open_id(record.id)?;
                    let mut info = BY_HANDLE_FILE_INFORMATION::default();
                    unsafe { GetFileInformationByHandle(handle.0, &mut info) }.ok()?;
                    if info.nNumberOfLinks != 1 {
                        return None;
                    }
                }
                let parent_branch = match parents.entry(record.parent_id) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let handle = self.open_id(record.parent_id)?;
                        let length = unsafe {
                            GetFinalPathNameByHandleW(handle.0, &mut path_units, VOLUME_NAME_DOS)
                        };
                        if length == 0 || length as usize >= path_units.len() {
                            return None;
                        }
                        let path =
                            PathBuf::from(OsString::from_wide(&path_units[..length as usize]));
                        let relative = path.strip_prefix(root).ok()?;
                        entry.insert(branch(relative).map(std::ffi::OsStr::to_owned))
                    }
                };
                dirty.insert(match parent_branch {
                    Some(name) => name.clone(),
                    None => record.name()?,
                });
            }
            request.StartUsn = next_usn;
        }
        Some(dirty)
    }
}

struct JournalRecord<'a> {
    id: u64,
    parent_id: u64,
    usn: i64,
    reason: u32,
    attributes: u32,
    bytes: &'a [u8],
}

fn read_array<const N: usize>(data: &[u8], offset: usize) -> Option<[u8; N]> {
    data.get(offset..offset + N)?.try_into().ok()
}

impl<'a> JournalRecord<'a> {
    fn read(records: &mut &'a [u8]) -> Option<Self> {
        // USN_RECORD_V2 uses 64-bit NTFS identifiers. Other versions require a full crawl.
        let length = u32::from_le_bytes(read_array(records, 0)?) as usize;
        let bytes = records.get(..length)?;
        if u16::from_le_bytes(read_array(bytes, 4)?) != 2 || length < 60 {
            return None;
        }
        *records = records.get(length..)?;
        Some(Self {
            id: u64::from_le_bytes(read_array(bytes, 8)?),
            parent_id: u64::from_le_bytes(read_array(bytes, 16)?),
            usn: i64::from_le_bytes(read_array(bytes, 24)?),
            reason: u32::from_le_bytes(read_array(bytes, 40)?),
            attributes: u32::from_le_bytes(read_array(bytes, 52)?),
            bytes,
        })
    }

    fn name(&self) -> Option<OsString> {
        let size = u16::from_le_bytes(read_array(self.bytes, 56)?) as usize;
        let offset = u16::from_le_bytes(read_array(self.bytes, 58)?) as usize;
        if size == 0 || size % 2 != 0 || offset < 60 {
            return None;
        }
        let name: Vec<_> = self
            .bytes
            .get(offset..offset + size)?
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        if name.contains(&0) {
            return None;
        }
        let name = OsString::from_wide(&name);
        (branch(Path::new(&name)) == Some(name.as_os_str())).then_some(name)
    }
}

fn compare(previous: &Index, current: &Index) -> Vec<FolderChange> {
    let uncertain = |index: &Index| -> HashSet<PathBuf> {
        index
            .unreadable
            .iter()
            .flat_map(|path| path.ancestors())
            .map(Path::to_path_buf)
            .collect()
    };
    let previous_uncertain = uncertain(previous);
    let current_uncertain = uncertain(current);
    let covered = |path: &Path, index: &Index, uncertain: &HashSet<PathBuf>| {
        !uncertain.contains(path)
            && !path
                .ancestors()
                .any(|parent| index.unreadable.contains(parent))
    };

    let make_change = |path: &Path, previous_bytes, current_bytes| {
        (previous_bytes != current_bytes
            && covered(path, previous, &previous_uncertain)
            && covered(path, current, &current_uncertain))
        .then(|| FolderChange {
            path: path.to_path_buf(),
            previous_bytes,
            current_bytes,
        })
    };
    let mut changes: Vec<_> = current
        .folders
        .iter()
        .filter_map(|(path, &bytes)| {
            make_change(
                path,
                previous.folders.get(path).copied().unwrap_or_default(),
                bytes,
            )
        })
        .chain(previous.folders.iter().filter_map(|(path, &bytes)| {
            (!current.folders.contains_key(path))
                .then(|| make_change(path, bytes, 0))
                .flatten()
        }))
        .collect();
    let rank = |a: &FolderChange, b: &FolderChange| {
        let delta = |entry: &FolderChange| entry.current_bytes.abs_diff(entry.previous_bytes);
        delta(b).cmp(&delta(a)).then_with(|| a.path.cmp(&b.path))
    };
    if changes.len() > DISPLAY_LIMIT {
        changes.select_nth_unstable_by(DISPLAY_LIMIT, rank);
        changes.truncate(DISPLAY_LIMIT);
    }
    changes.sort_unstable_by(rank);
    changes
}

struct Entry {
    name: OsString,
    attributes: u32,
    bytes: u64,
}

struct Entries {
    handle: Option<HANDLE>,
    data: WIN32_FIND_DATAW,
    first: bool,
}

fn error_is(
    error: &comum::windows::core::Error,
    code: comum::windows::Win32::Foundation::WIN32_ERROR,
) -> bool {
    error.code() == code.to_hresult()
}

impl Entries {
    fn open(path: &Path) -> comum::windows::core::Result<Self> {
        let path_data = wide(path);
        let attributes = unsafe { GetFileAttributesW(PCWSTR(path_data.as_ptr())) };
        if attributes == u32::MAX {
            return Err(comum::windows::core::Error::from_win32());
        }
        if attributes & SKIP_ATTRIBUTES != 0 || attributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
            return Err(ERROR_FILE_NOT_FOUND.into());
        }
        let pattern = wide(&path.join("*"));
        let mut data = WIN32_FIND_DATAW::default();
        let start = unsafe {
            FindFirstFileExW(
                PCWSTR(pattern.as_ptr()),
                FindExInfoBasic,
                (&mut data as *mut WIN32_FIND_DATAW).cast::<c_void>(),
                FindExSearchNameMatch,
                None,
                FIND_FIRST_EX_LARGE_FETCH,
            )
        };
        let handle = match start {
            Ok(handle) => Some(handle),
            Err(error) if error_is(&error, ERROR_FILE_NOT_FOUND) => None,
            Err(error) => return Err(error),
        };
        Ok(Self {
            handle,
            data,
            first: true,
        })
    }

    fn next(&mut self) -> Option<comum::windows::core::Result<Entry>> {
        let handle = self.handle?;
        loop {
            if !std::mem::take(&mut self.first) {
                if let Err(error) = unsafe { FindNextFileW(handle, &mut self.data) } {
                    return if error_is(&error, ERROR_NO_MORE_FILES) {
                        None
                    } else {
                        Some(Err(error))
                    };
                }
            }
            let name = &self.data.cFileName;
            let name = &name[..name
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(name.len())];
            if name == [46] || name == [46, 46] {
                continue;
            }
            return Some(Ok(Entry {
                name: OsString::from_wide(name),
                attributes: self.data.dwFileAttributes,
                bytes: (u64::from(self.data.nFileSizeHigh) << 32)
                    | u64::from(self.data.nFileSizeLow),
            }));
        }
    }
}

impl Drop for Entries {
    fn drop(&mut self) {
        if let Some(handle) = self.handle {
            let _ = unsafe { FindClose(handle) };
        }
    }
}

struct Folder {
    path: PathBuf,
    entries: Entries,
    bytes: u64,
}

fn scan_index(
    native: &Path,
    display: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(ScanProgress),
    mut index: Index,
    dirty: Option<&HashSet<OsString>>,
) -> comum::windows::core::Result<(Index, bool)> {
    if cancel.load(Ordering::Relaxed) {
        return Ok((index, false));
    }
    index.incremental = dirty.is_some();
    let mut stack = vec![Folder {
        path: PathBuf::new(),
        entries: Entries::open(native)?,
        bytes: 0,
    }];
    let mut visited = 0;
    let mut largest = BTreeSet::new();
    for (path, &bytes) in &index.folders {
        keep_largest(&mut largest, path, bytes);
    }
    progress(scan_progress(
        visited,
        &index,
        display,
        largest.iter().rev(),
    ));
    let mut last_update = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            let mut nested = 0u64;
            for folder in stack.iter().rev().take(stack.len().saturating_sub(1)) {
                nested = nested.saturating_add(folder.bytes);
                index.folders.insert(folder.path.clone(), nested);
            }
            return Ok((index, false));
        }
        let Some(folder) = stack.last_mut() else {
            break;
        };
        let next = folder.entries.next();
        let at_root = folder.path.as_os_str().is_empty();
        let next = match next {
            Some(Ok(entry)) => Some(entry),
            Some(Err(error)) if at_root => return Err(error),
            Some(Err(_)) => {
                index.skip(&folder.path);
                index.unreadable.insert(folder.path.clone());
                None
            }
            None => None,
        };
        match next {
            Some(entry) if at_root && dirty.is_some_and(|dirty| !dirty.contains(&entry.name)) => {}
            Some(entry) => {
                visited += 1;
                if entry.attributes & SKIP_ATTRIBUTES != 0 {
                    index.skip(&folder.path.join(entry.name));
                } else if entry.attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
                    let path = folder.path.join(entry.name);
                    match Entries::open(&native.join(&path)) {
                        Ok(entries) => stack.push(Folder {
                            path,
                            entries,
                            bytes: 0,
                        }),
                        Err(_) => {
                            index.skip(&path);
                            index.unreadable.insert(path);
                        }
                    }
                } else {
                    folder.bytes = folder.bytes.saturating_add(entry.bytes);
                }
            }
            None => {
                let folder = stack.pop().unwrap();
                if let Some(parent) = stack.last_mut() {
                    parent.bytes = parent.bytes.saturating_add(folder.bytes);
                    keep_largest(&mut largest, &folder.path, folder.bytes);
                    index.folders.insert(folder.path, folder.bytes);
                }
            }
        }
        if (visited & 127) == 0 && last_update.elapsed() >= Duration::from_millis(300) {
            let mut candidates = largest.clone();
            let mut nested = 0u64;
            for folder in stack.iter().rev().take(stack.len().saturating_sub(1)) {
                nested = nested.saturating_add(folder.bytes);
                if nested != 0 {
                    candidates.insert((nested, folder.path.clone()));
                }
            }
            progress(ScanProgress {
                visited,
                skipped: index.skipped,
                incremental: index.incremental,
                folders: candidates
                    .into_iter()
                    .rev()
                    .take(LIVE_LIMIT)
                    .map(|(bytes, path)| FolderSize {
                        path: display.join(path),
                        bytes,
                    })
                    .collect(),
            });
            last_update = Instant::now();
        }
    }
    progress(scan_progress(
        visited,
        &index,
        display,
        largest.iter().rev(),
    ));
    index.scanned_at = now();
    Ok((index, true))
}

fn scan_progress<'a>(
    visited: u64,
    index: &Index,
    root: &Path,
    folders: impl Iterator<Item = &'a (u64, PathBuf)>,
) -> ScanProgress {
    ScanProgress {
        visited,
        skipped: index.skipped,
        incremental: index.incremental,
        folders: folders
            .take(LIVE_LIMIT)
            .map(|(bytes, path)| FolderSize {
                path: root.join(path),
                bytes: *bytes,
            })
            .collect(),
    }
}

fn keep_largest(largest: &mut BTreeSet<(u64, PathBuf)>, path: &Path, bytes: u64) {
    if bytes != 0
        && (largest.len() < LIVE_LIMIT
            || largest
                .first()
                .is_some_and(|(smallest, _)| bytes >= *smallest))
    {
        largest.insert((bytes, path.to_path_buf()));
        if largest.len() > LIVE_LIMIT {
            largest.pop_first();
        }
    }
}

fn read_u64(reader: &mut impl Read) -> io::Result<u64> {
    let mut bytes = [0; 8];
    reader.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

fn write_u64(writer: &mut impl Write, value: u64) -> io::Result<()> {
    writer.write_all(&value.to_le_bytes())
}

fn invalid_snapshot() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Historique de stockage illisible",
    )
}

fn read_os(reader: &mut impl Read) -> io::Result<OsString> {
    let len = read_u64(reader)?;
    if len > 32_767 {
        return Err(invalid_snapshot());
    }
    let mut bytes = vec![0; len as usize * 2];
    reader.read_exact(&mut bytes)?;
    let data: Vec<_> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    if data.contains(&0) {
        return Err(invalid_snapshot());
    }
    Ok(OsString::from_wide(&data))
}

fn write_os(writer: &mut impl Write, value: &std::ffi::OsStr) -> io::Result<()> {
    let bytes: Vec<_> = value.encode_wide().flat_map(u16::to_le_bytes).collect();
    write_u64(writer, bytes.len() as u64 / 2)?;
    writer.write_all(&bytes)
}

fn read_relative(reader: &mut impl Read) -> io::Result<PathBuf> {
    let path = PathBuf::from(read_os(reader)?);
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(invalid_snapshot());
    }
    Ok(path)
}

fn read_header(reader: &mut impl Read) -> io::Result<Volume> {
    let mut magic = [0; MAGIC.len()];
    reader.read_exact(&mut magic)?;
    if magic != MAGIC {
        return Err(invalid_snapshot());
    }
    let id = read_os(reader)?
        .into_string()
        .map_err(|_| invalid_snapshot())?;
    let root = read_os(reader)?;
    let root_text = root.to_string_lossy();
    let [letter, b':', b'\\'] = root_text.as_bytes() else {
        return Err(invalid_snapshot());
    };
    if !letter.is_ascii_uppercase() || !valid_id(&id) {
        return Err(invalid_snapshot());
    }
    let label = read_os(reader)?.to_string_lossy().into_owned();
    let total_bytes = read_u64(reader)?;
    let free_bytes = read_u64(reader)?;
    Ok(Volume {
        id,
        root: root.into(),
        label,
        total_bytes,
        free_bytes,
        connected: false,
    })
}

fn snapshot_reader(volume: &Volume) -> io::Result<BufReader<File>> {
    let mut reader = BufReader::new(File::open(snapshot_path(volume)?)?);
    if read_header(&mut reader)?.id != volume.id {
        return Err(invalid_snapshot());
    }
    Ok(reader)
}

fn read_preview(reader: &mut impl Read, root: &Path) -> io::Result<ScanResult> {
    let scanned_at = read_u64(reader)?;
    let skipped = read_u64(reader)?;
    let previous = read_u64(reader)?;
    let incremental = read_u64(reader)? != 0;
    let n_folders = read_u64(reader)?;
    if n_folders > DISPLAY_LIMIT as u64 {
        return Err(invalid_snapshot());
    }
    let mut folders = Vec::with_capacity(n_folders as usize);
    for _ in 0..n_folders {
        folders.push(FolderSize {
            path: root.join(read_relative(reader)?),
            bytes: read_u64(reader)?,
        });
    }
    let n_changes = read_u64(reader)?;
    if n_changes > DISPLAY_LIMIT as u64 {
        return Err(invalid_snapshot());
    }
    let mut changes = Vec::with_capacity(n_changes as usize);
    for _ in 0..n_changes {
        changes.push(FolderChange {
            path: root.join(read_relative(reader)?),
            previous_bytes: read_u64(reader)?,
            current_bytes: read_u64(reader)?,
        });
    }
    Ok(ScanResult {
        snapshot: Snapshot {
            scanned_at,
            folders,
            skipped,
        },
        changes,
        previous_scan_at: (previous != 0).then_some(previous),
        completed: true,
        save_error: None,
        incremental,
    })
}

fn write_preview(writer: &mut impl Write, preview: &ScanResult) -> io::Result<()> {
    write_u64(writer, preview.snapshot.scanned_at)?;
    write_u64(writer, preview.snapshot.skipped)?;
    write_u64(writer, preview.previous_scan_at.unwrap_or_default())?;
    write_u64(writer, u64::from(preview.incremental))?;
    write_u64(writer, preview.snapshot.folders.len() as u64)?;
    for folder in &preview.snapshot.folders {
        write_os(writer, folder.path.as_os_str())?;
        write_u64(writer, folder.bytes)?;
    }
    write_u64(writer, preview.changes.len() as u64)?;
    for change in &preview.changes {
        write_os(writer, change.path.as_os_str())?;
        write_u64(writer, change.previous_bytes)?;
        write_u64(writer, change.current_bytes)?;
    }
    Ok(())
}

fn load_index(volume: &Volume) -> io::Result<Index> {
    let mut reader = snapshot_reader(volume)?;
    let preview = read_preview(&mut reader, Path::new(""))?;
    let mut index = Index {
        scanned_at: preview.snapshot.scanned_at,
        skipped: preview.snapshot.skipped,
        ..Index::default()
    };
    let journal_id = read_u64(&mut reader)?;
    let journal_usn = read_u64(&mut reader)? as i64;
    index.journal_cursor =
        (journal_id != 0 && journal_usn >= 0).then_some((journal_id, journal_usn));
    for _ in 0..read_u64(&mut reader)? {
        let path = read_relative(&mut reader)?;
        let bytes = read_u64(&mut reader)?;
        index.folders.insert(path, bytes);
    }
    for _ in 0..read_u64(&mut reader)? {
        index.unreadable.insert(read_relative(&mut reader)?);
    }
    for _ in 0..read_u64(&mut reader)? {
        let path = read_relative(&mut reader)?;
        if path.components().count() != 1 {
            return Err(invalid_snapshot());
        }
        index
            .skipped_by_branch
            .insert(path.into_os_string(), read_u64(&mut reader)?);
    }
    Ok(index)
}

fn save_index(volume: &Volume, index: &Index, cancel: &AtomicBool) -> io::Result<bool> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let path = snapshot_path(volume)?;
    fs::create_dir_all(path.parent().ok_or_else(invalid_snapshot)?)?;
    let temporary = path.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let saved = (|| {
        let mut writer = BufWriter::new(file);
        writer.write_all(&MAGIC)?;
        write_os(&mut writer, volume.id.as_ref())?;
        write_os(&mut writer, volume.root.as_os_str())?;
        write_os(&mut writer, volume.label.as_ref())?;
        write_u64(&mut writer, volume.total_bytes)?;
        write_u64(&mut writer, volume.free_bytes)?;
        write_preview(&mut writer, &index.result(Path::new(""), true))?;
        let (journal_id, journal_usn) = index.journal_cursor.unwrap_or_default();
        write_u64(&mut writer, journal_id)?;
        write_u64(&mut writer, journal_usn as u64)?;
        write_u64(&mut writer, index.folders.len() as u64)?;
        for (path, &bytes) in &index.folders {
            if cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }
            write_os(&mut writer, path.as_os_str())?;
            write_u64(&mut writer, bytes)?;
        }
        write_u64(&mut writer, index.unreadable.len() as u64)?;
        for path in &index.unreadable {
            write_os(&mut writer, path.as_os_str())?;
        }
        write_u64(&mut writer, index.skipped_by_branch.len() as u64)?;
        for (name, &count) in &index.skipped_by_branch {
            write_os(&mut writer, name)?;
            write_u64(&mut writer, count)?;
        }
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);
        if cancel.load(Ordering::Relaxed) {
            return Ok(false);
        }
        fs::rename(&temporary, &path)?;
        Ok(true)
    })();
    if !matches!(saved, Ok(true)) {
        let _ = fs::remove_file(temporary);
    }
    saved
}
