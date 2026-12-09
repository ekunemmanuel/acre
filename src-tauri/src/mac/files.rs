//! Files, the disk and the Trash, as macOS has them.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::macos::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Cloud item that isn't downloaded. Reading such a folder would download it.
const SF_DATALESS: u32 = 0x4000_0000;
/// Chrome and similar apps keep instant copies of themselves in folders with this
/// ending. The copies share the original's space, so counting them adds gigabytes
/// that aren't really used.
const SHARED_COPIES: &str = ".code_sign_clone";
const DATA_VOLUME: &str = "/System/Volumes/Data";

pub const TRASH_NAME: &str = "Trash";
pub const SMALL_FILES: &str = "Many small files together. Open the folder in Finder to see them.";
pub const APP_REFUSED: &str =
    "macOS wouldn't let Acre remove it. Use Show in Finder and move it to the Trash there.";
pub const DELETE_REFUSED: &str =
    "macOS wouldn't delete it. Try Show in Finder and delete it there.";
pub const NOT_IN_TRASH: &str = "It isn't in the Trash, so Acre won't delete it.";
pub const TRASH_CHANGED: &str = "The Trash has changed. Check it again.";

pub struct Entry {
    pub name: OsString,
    pub folder: bool,
    /// Space really used on disk, not the file's nominal length.
    pub size: u64,
    pub modified: i64,
    /// Set when the file may have several names, so it's only counted once.
    pub id: Option<u64>,
}

/// Lists folders without following links or leaving the disk it started on.
pub struct Reader {
    device: u64,
}

impl Reader {
    pub fn new(root: &Path) -> io::Result<Self> {
        Ok(Self {
            device: fs::metadata(root)?.st_dev(),
        })
    }

    pub fn read(&self, folder: &Path) -> io::Result<Vec<Entry>> {
        let mut found = vec![];
        for entry in fs::read_dir(folder)?.flatten() {
            // Doesn't follow symbolic links.
            let Ok(meta) = entry.metadata() else { continue };
            let name = entry.file_name();
            if meta.is_dir()
                && (meta.st_dev() != self.device
                    || meta.st_flags() & SF_DATALESS != 0
                    || name.to_string_lossy().ends_with(SHARED_COPIES))
            {
                continue;
            }
            found.push(Entry {
                name,
                folder: meta.is_dir(),
                size: meta.st_blocks() * 512,
                modified: meta.st_mtime(),
                id: (meta.st_nlink() > 1).then(|| meta.st_ino()),
            });
        }
        Ok(found)
    }
}

/// The same file has two names on macOS: /Users/x and /System/Volumes/Data/Users/x.
pub fn normalise(path: &Path) -> PathBuf {
    match path.strip_prefix(DATA_VOLUME) {
        Ok(rest) => Path::new("/").join(rest),
        Err(_) => path.to_path_buf(),
    }
}

/// A scanned folder as text, in a form that can be scanned again.
pub fn root_text(root: &Path) -> String {
    root.display().to_string()
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

pub fn whole_disk() -> Option<PathBuf> {
    Some(DATA_VOLUME.into())
}

pub fn trash_for(home: &Path) -> PathBuf {
    home.join(".Trash")
}

/// Total and free bytes.
pub fn disk_space() -> Option<(u64, u64)> {
    let path = std::ffi::CString::new(DATA_VOLUME).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `path` is a valid C string and `stat` is large enough for the result.
    let stat = unsafe {
        if libc::statfs(path.as_ptr(), stat.as_mut_ptr()) != 0 {
            return None;
        }
        stat.assume_init()
    };
    let block = u64::from(stat.f_bsize);
    Some((stat.f_blocks * block, stat.f_bavail * block))
}

/// Whether the name means the same file to every part of the system.
pub fn is_exact_name(_name: &OsStr) -> bool {
    true
}

/// Tells apart two things that had the same name at different times.
pub fn identity(path: &Path) -> io::Result<u64> {
    Ok(path.symlink_metadata()?.st_ino())
}

/// Returns where macOS put it, since the Trash renames things that share a name.
pub fn to_trash(path: &Path) -> Result<PathBuf, String> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    objc2::rc::autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let mut moved = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut moved))
            .map_err(|e| format!("macOS wouldn't move it: {}", e.localizedDescription()))?;
        Ok(moved
            .and_then(|url| url.path())
            .map(|p| PathBuf::from(p.to_string()))
            .unwrap_or_default())
    })
}

/// Puts one item back, never over something that has taken its place since.
pub fn put_back(in_trash: &Path, from: &Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|e| e.to_string());
    let (source, target) = (c(in_trash)?, c(from)?);
    // SAFETY: both are valid C strings that outlive the call.
    if unsafe { libc::renamex_np(source.as_ptr(), target.as_ptr(), libc::RENAME_EXCL) } == 0 {
        return Ok(());
    }
    Err(match io::Error::last_os_error().raw_os_error() {
        Some(libc::EEXIST) => "Something else now has its name and place.".into(),
        _ => "Open the Trash, right-click it and choose Put Back.".into(),
    })
}

/// Finder's own note of where things came from, and not something thrown away.
pub fn is_trash_note(name: &OsStr) -> bool {
    name == ".DS_Store"
}

/// What something in the Trash was called before, if its name there is different.
pub fn name_before_trash(_in_trash: &Path) -> Option<String> {
    None
}

/// Tidies up after something in the Trash was deleted.
pub fn deleted_from_trash(_in_trash: &Path) {}

/// Some tools make their folders read-only, which stops their contents being deleted.
pub fn unlock(folder: &Path) {
    use std::os::unix::fs::PermissionsExt;
    // Changing a link would change whatever it points to.
    if !folder.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return;
    }
    let _ = fs::set_permissions(folder, fs::Permissions::from_mode(0o700));
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            unlock(&entry.path());
        }
    }
}

/// Selects it in Finder.
pub fn show(path: &Path) -> Result<(), String> {
    open(&["-R".as_ref(), path.as_os_str()])
}

pub fn open_trash() -> Result<(), String> {
    let home = home().ok_or("No home folder found.")?;
    open(&[trash_for(&home).as_os_str()])
}

pub fn open_access_settings() -> Result<(), String> {
    open(&["x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles".as_ref()])
}

fn open(args: &[&OsStr]) -> Result<(), String> {
    let status = Command::new("/usr/bin/open")
        .args(args)
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("macOS couldn't open that.".into())
    }
}

/// What the shared tests need to know about this system.
#[cfg(test)]
pub mod testing {
    use super::*;

    /// A cache Acre may clear, and a folder it must never touch, inside a home folder.
    pub const CACHE: &str = "Library/Caches/app";
    pub const SECRET: &str = "Library/Keychains";
    pub const PROTECTED: &str = "Library";
    pub const TRASH_NOTE: &str = ".DS_Store";

    pub fn link_folder(target: &Path, link: &Path) {
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    /// The other name for the same file.
    pub fn other_name(path: &Path) -> PathBuf {
        let real = path.canonicalize().unwrap();
        Path::new(DATA_VOLUME).join(real.strip_prefix("/").unwrap())
    }

    #[test]
    fn leaves_out_copies_that_share_their_space() {
        let tmp = tempfile::tempdir().unwrap();
        for p in ["app", "com.app.code_sign_clone/app"] {
            let path = tmp.path().join(p);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        let found = Reader::new(tmp.path()).unwrap().read(tmp.path()).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "app");
    }
}
