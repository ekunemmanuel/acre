//! Files, the disk and the Recycle Bin, as Windows has them.
//!
//! The Recycle Bin is the folder `$Recycle.Bin\<account>` at the top of each disk.
//! Each thing in it is a pair: `$Rxxxxxx` is the thing itself and `$Ixxxxxx` is a
//! note of its old name and place. Like on the Mac, Acre looks after one Recycle Bin,
//! the one on the disk with the home folder.

pub use super::recycle::{put_back, to_trash};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::Command;
use std::sync::OnceLock;
use windows::Win32::Foundation::{ERROR_NO_MORE_FILES, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_ID_BOTH_DIR_INFO, FILE_LIST_DIRECTORY, FileIdBothDirectoryInfo, GetDiskFreeSpaceExW,
    GetFileInformationByHandle, GetFileInformationByHandleEx,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, PWSTR};

pub const TRASH_NAME: &str = "Recycle Bin";
pub const SMALL_FILES: &str =
    "Many small files together. Open the folder in File Explorer to see them.";
pub const APP_REFUSED: &str = "Open Settings, then Apps, and uninstall it there.";
pub const DELETE_REFUSED: &str =
    "Windows wouldn't delete it. A program may be using it. Close it and try again.";
pub const NOT_IN_TRASH: &str = "It isn't in the Recycle Bin, so Acre won't delete it.";
pub const TRASH_CHANGED: &str = "The Recycle Bin has changed. Check it again.";

windows::core::link!("shell32.dll" "system" fn SHUpdateRecycleBinIcon());

const BIN: &str = "$Recycle.Bin";

pub struct Entry {
    pub name: OsString,
    pub folder: bool,
    /// Space really used on disk, not the file's nominal length.
    pub size: u64,
    pub modified: i64,
    /// Set when the file may have several names, so it's only counted once.
    pub id: Option<u64>,
}

/// Lists folders without following links, which could lead to other disks or in circles.
pub struct Reader;

/// Set in the kind of every link that stands for another place.
const NAME_SURROGATE: u32 = 0x2000_0000;

impl Reader {
    pub fn new(_root: &Path) -> io::Result<Self> {
        Ok(Self)
    }

    pub fn read(&self, folder: &Path) -> io::Result<Vec<Entry>> {
        let mut found = read_fast(folder)?;
        if is_a_bin(folder) {
            found.retain(|e| !is_trash_note(&e.name));
        }
        Ok(found)
    }
}

fn is_a_bin(folder: &Path) -> bool {
    folder
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|n| n.eq_ignore_ascii_case(BIN))
}

/// Asks for whole folders at once. One question per file would be many times slower,
/// and only this way says how much space a file takes without opening it.
fn read_fast(folder: &Path) -> io::Result<Vec<Entry>> {
    const WORDS: usize = 8 * 1024;
    let dir = fs::OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(folder)?;
    let handle = HANDLE(dir.as_raw_handle());
    // In 8-byte pieces, which is the alignment Windows writes with.
    let mut buffer = vec![0u64; WORDS];
    let mut found = vec![];
    let mut first = true;
    loop {
        // SAFETY: the handle is open and the size given is the size of the buffer.
        let more = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileIdBothDirectoryInfo,
                buffer.as_mut_ptr().cast(),
                (WORDS * 8) as u32,
            )
        };
        match more {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => return Ok(found),
            // Some disks, such as USB sticks, can't answer this question.
            Err(_) if first => return read_simple(folder),
            Err(e) => return Err(e.into()),
        }
        first = false;
        let start = buffer.as_ptr().cast::<u8>();
        let mut offset = 0;
        loop {
            // SAFETY: Windows filled the buffer with a chain of these, each starting
            // where the one before says, with its name straight after it.
            let (next, entry) = unsafe {
                let at = start.add(offset).cast::<FILE_ID_BOTH_DIR_INFO>();
                let name = std::slice::from_raw_parts(
                    (&raw const (*at).FileName).cast::<u16>(),
                    (*at).FileNameLength as usize / 2,
                );
                ((*at).NextEntryOffset as usize, read_entry(&*at, name))
            };
            found.extend(entry);
            if next == 0 {
                break;
            }
            offset += next;
        }
    }
}

fn read_entry(info: &FILE_ID_BOTH_DIR_INFO, name: &[u16]) -> Option<Entry> {
    let name = OsString::from_wide(name);
    let has = |flag: u32| info.FileAttributes & flag != 0;
    // For links, Windows puts the kind of link in this field.
    let link = has(FILE_ATTRIBUTE_REPARSE_POINT.0) && info.EaSize & NAME_SURROGATE != 0;
    let folder = has(FILE_ATTRIBUTE_DIRECTORY.0);
    // Opening a cloud folder that isn't on this computer would download it.
    let in_cloud = folder && has(FILE_ATTRIBUTE_RECALL_ON_OPEN.0);
    if name == "." || name == ".." || link || in_cloud {
        return None;
    }
    Some(Entry {
        name,
        folder,
        size: info.AllocationSize.max(0) as u64,
        modified: unix_seconds(info.LastWriteTime),
        id: (!folder && info.FileId != 0).then_some(info.FileId as u64),
    })
}

fn read_simple(folder: &Path) -> io::Result<Vec<Entry>> {
    Ok(fs::read_dir(folder)?
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            (!meta.is_symlink()).then(|| Entry {
                name: entry.file_name(),
                folder: meta.is_dir(),
                size: meta.file_size(),
                modified: unix_seconds(meta.last_write_time() as i64),
                id: None,
            })
        })
        .collect())
}

/// Windows counts in tenths of a microsecond since 1601.
pub fn unix_seconds(windows_time: i64) -> i64 {
    (windows_time / 10_000_000 - 11_644_473_600).max(0)
}

/// The same file has two names on Windows: C:\x and \\?\C:\x.
pub fn normalise(path: &Path) -> PathBuf {
    let mut parts = path.components();
    if let Some(Component::Prefix(prefix)) = parts.next()
        && let Prefix::VerbatimDisk(letter) | Prefix::Disk(letter) = prefix.kind()
        && path.has_root()
    {
        let mut plain = PathBuf::from(format!("{}:\\", char::from(letter.to_ascii_uppercase())));
        plain.extend(parts.skip(1));
        return plain;
    }
    path.to_path_buf()
}

/// A scanned folder as text, in a form that can be scanned again.
pub fn root_text(root: &Path) -> String {
    normalise(root).display().to_string()
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

fn top_of_disk(path: &Path) -> PathBuf {
    path.ancestors().last().unwrap_or(path).to_path_buf()
}

pub fn whole_disk() -> Option<PathBuf> {
    Some(top_of_disk(&normalise(&home()?)))
}

pub fn trash_for(home: &Path) -> PathBuf {
    let bin = top_of_disk(&normalise(home)).join(BIN);
    match account() {
        Some(id) => bin.join(id),
        // Nothing has this name, so nothing is taken for the Recycle Bin.
        None => bin.join("unknown account"),
    }
}

/// The number Windows knows this account by, which names its Recycle Bin.
fn account() -> Option<&'static str> {
    static ID: OnceLock<Option<String>> = OnceLock::new();
    ID.get_or_init(|| {
        // SAFETY: every buffer is as large as the size given for it, and what
        // Windows allocates is freed once.
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
            let mut buffer = [0u64; 32];
            let mut used = 0;
            let read = GetTokenInformation(
                token,
                TokenUser,
                Some(buffer.as_mut_ptr().cast()),
                size_of_val(&buffer) as u32,
                &mut used,
            );
            let _ = windows::Win32::Foundation::CloseHandle(token);
            read.ok()?;
            let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
            let mut text = PWSTR::null();
            ConvertSidToStringSidW(user.User.Sid, &mut text).ok()?;
            let id = text.to_string().ok();
            LocalFree(Some(HLOCAL(text.0.cast())));
            id
        }
    })
    .as_deref()
}

/// Total and free bytes.
pub fn disk_space() -> Option<(u64, u64)> {
    let disk = HSTRING::from(whole_disk()?.as_os_str());
    let (mut free, mut total) = (0, 0);
    // SAFETY: both numbers outlive the call.
    unsafe { GetDiskFreeSpaceExW(&disk, Some(&mut free), Some(&mut total), None) }.ok()?;
    Some((total, free))
}

/// Whether the name means the same file to every part of the system. Most of Windows
/// drops a dot or space at the end, and would act on the neighbour without it.
pub fn is_exact_name(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    !name.ends_with(['.', ' ']) && !name.contains('\u{fffd}')
}

/// Tells apart two things that had the same name at different times.
pub fn identity(path: &Path) -> io::Result<u64> {
    let file = fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open and `info` outlives the call.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }?;
    Ok(u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow))
}

/// Windows' own notes, and not something thrown away.
pub fn is_trash_note(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    name.starts_with("$I") || name.eq_ignore_ascii_case("desktop.ini")
}

/// The note that belongs to something in the Recycle Bin.
pub fn note_for(in_trash: &Path) -> Option<PathBuf> {
    let name = in_trash.file_name()?.to_str()?;
    Some(in_trash.with_file_name(format!("$I{}", name.strip_prefix("$R")?)))
}

/// What something in the Recycle Bin was called before.
pub fn name_before_trash(in_trash: &Path) -> Option<String> {
    let old = old_path(&fs::read(note_for(in_trash)?).ok()?)?;
    Some(old.rsplit('\\').next()?.to_string())
}

/// Reads a note: its version, the size, the time, and then the old path.
fn old_path(note: &[u8]) -> Option<String> {
    let version = i64::from_le_bytes(note.get(..8)?.try_into().ok()?);
    let text = match version {
        // Windows Vista to 8.
        1 => note.get(24..)?,
        // Windows 10 and later put the length first.
        2 => note.get(28..)?,
        _ => return None,
    };
    let letters: Vec<u16> = text
        .as_chunks()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .take_while(|&c| c != 0)
        .collect();
    let path = String::from_utf16_lossy(&letters);
    (!path.is_empty()).then_some(path)
}

/// Tidies up after something in the Recycle Bin was deleted.
pub fn deleted_from_trash(in_trash: &Path) {
    if let Some(note) = note_for(in_trash) {
        let _ = fs::remove_file(note);
    }
    if is_a_bin(in_trash.parent().unwrap_or(in_trash)) {
        // SAFETY: takes nothing and returns nothing.
        unsafe { SHUpdateRecycleBinIcon() };
    }
}

/// Read-only files can stop a folder being deleted.
pub fn unlock(path: &Path) {
    // Changing a link would change whatever it points to.
    let Ok(meta) = path.symlink_metadata() else {
        return;
    };
    if meta.is_symlink() {
        return;
    }
    let mut permissions = meta.permissions();
    if permissions.readonly() {
        #[expect(
            clippy::permissions_set_readonly_false,
            reason = "only on Unix does it open it to everyone"
        )]
        permissions.set_readonly(false);
        let _ = fs::set_permissions(path, permissions);
    }
    if meta.is_dir() {
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            unlock(&entry.path());
        }
    }
}

pub fn explorer() -> Command {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Command::new(Path::new(&windows).join("explorer.exe"))
}

/// Selects it in File Explorer.
pub fn show(path: &Path) -> Result<(), String> {
    let path = normalise(path);
    // Its folder looks empty in File Explorer, but the Recycle Bin shows it.
    if home().is_some_and(|home| path.starts_with(trash_for(&home))) {
        return open_trash();
    }
    if path.symlink_metadata().is_err() {
        return Err("It isn't there any more.".into());
    }
    // File Explorer wants the quotes exactly here. No file name can contain one.
    explorer()
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

pub fn open_trash() -> Result<(), String> {
    explorer()
        .arg("shell:RecycleBinFolder")
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

/// What the shared tests need to know about this system.
#[cfg(test)]
pub mod testing {
    use super::*;

    /// A cache Acre may clear, and a folder it must never touch, inside a home folder.
    pub const CACHE: &str = "AppData/Local/npm-cache";
    pub const SECRET: &str = "AppData/Roaming/Microsoft/Credentials";
    pub const PROTECTED: &str = "AppData";
    pub const TRASH_NOTE: &str = "desktop.ini";

    /// A junction, because other links need special rights.
    pub fn link_folder(target: &Path, link: &Path) {
        let status = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args(
                [normalise(link), normalise(target)]
                    .map(|p| p.display().to_string().replace('/', "\\")),
            )
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// The other name for the same file.
    pub fn other_name(path: &Path) -> PathBuf {
        path.canonicalize().unwrap()
    }

    #[test]
    fn one_name_for_each_file() {
        for (from, to) in [
            (r"\\?\C:\Users\x", r"C:\Users\x"),
            (r"c:\Users\x", r"C:\Users\x"),
            (r"\\?\C:\", r"C:\"),
            (r"\\server\share\x", r"\\server\share\x"),
        ] {
            assert_eq!(normalise(Path::new(from)), Path::new(to));
        }
    }

    #[test]
    fn reads_both_kinds_of_note() {
        let path: Vec<u8> = "C:\\a\\old name.mp4\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let note = |version: i64, extra: &[u8]| {
            [&version.to_le_bytes()[..], &[0; 16], extra, &path].concat()
        };
        for note in [note(1, &[]), note(2, &18u32.to_le_bytes())] {
            assert_eq!(old_path(&note).unwrap(), r"C:\a\old name.mp4");
            assert!(old_path(&note[..20]).is_none());
        }
        assert!(old_path(&note(3, &[])).is_none());
    }

    #[test]
    fn both_ways_of_reading_a_folder_agree() {
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..1500 {
            fs::write(tmp.path().join(format!("a rather long file name {i}")), "x").unwrap();
        }
        fs::create_dir(tmp.path().join("folder")).unwrap();
        link_folder(&tmp.path().join("folder"), &tmp.path().join("link"));
        let names = |mut found: Vec<Entry>| {
            found.sort_by(|a, b| a.name.cmp(&b.name));
            found
                .into_iter()
                .map(|e| (e.name, e.folder, e.modified))
                .collect::<Vec<_>>()
        };
        let fast = names(read_fast(tmp.path()).unwrap());
        assert_eq!(fast.len(), 1501);
        assert_eq!(fast, names(read_simple(tmp.path()).unwrap()));
    }

    #[test]
    fn knows_the_account_and_the_disk() {
        assert!(account().unwrap().starts_with("S-1-5-"));
        let (total, free) = disk_space().unwrap();
        assert!(free > 0 && free < total);
    }

    #[test]
    fn names_that_windows_would_change_are_refused() {
        assert!(is_exact_name("report.txt".as_ref()));
        assert!(!is_exact_name("report.".as_ref()) && !is_exact_name("report ".as_ref()));
    }
}
