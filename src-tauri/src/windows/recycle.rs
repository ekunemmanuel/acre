//! Moves things to the Recycle Bin and back.

use super::files::{normalise, note_for};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use windows::Win32::Foundation::{E_ABORT, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS};
use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE,
    FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
    IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, Result as WinResult, implement};

const TOO_BIG: &str =
    "The Recycle Bin can't hold it, and Windows would delete it for good. Acre left it alone.";
const IN_USE: &str = "Windows wouldn't move it. A program may be using it. Close it and try again.";

#[derive(Default)]
struct Seen {
    /// Windows was about to delete it for good.
    would_delete: bool,
    moved_to: Option<PathBuf>,
}

/// Follows what Windows does, and stops it if that isn't what was asked.
#[implement(IFileOperationProgressSink)]
struct Watcher(Rc<RefCell<Seen>>);

impl IFileOperationProgressSink_Impl for Watcher_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> WinResult<()> {
        // Missing when the bin is turned off or too small, or the disk has none.
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            self.0.borrow_mut().would_delete = true;
            return Err(E_ABORT.into());
        }
        Ok(())
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: HRESULT,
        created: Ref<IShellItem>,
    ) -> WinResult<()> {
        if let Some(item) = created.as_ref() {
            // SAFETY: the text is copied before it's freed, once.
            unsafe {
                let text = item.GetDisplayName(SIGDN_FILESYSPATH)?;
                self.0.borrow_mut().moved_to = text.to_string().ok().map(PathBuf::from);
                CoTaskMemFree(Some(text.0.cast()));
            }
        }
        Ok(())
    }
    fn StartOperations(&self) -> WinResult<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> WinResult<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> WinResult<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> WinResult<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> WinResult<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> WinResult<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> WinResult<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> WinResult<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> WinResult<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> WinResult<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> WinResult<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> WinResult<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> WinResult<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> WinResult<()> {
        Ok(())
    }
}

/// Returns where Windows put it, since everything in the Recycle Bin gets a new name.
pub fn to_trash(path: &Path) -> Result<PathBuf, String> {
    let path = normalise(path);
    // Windows needs this done on a thread set up for it, so it gets its own.
    std::thread::spawn(move || {
        // SAFETY: closed again below, on the same thread.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(|e| e.message())?;
        let result = recycle(&path);
        // SAFETY: matches the call above.
        unsafe { CoUninitialize() };
        result
    })
    .join()
    .map_err(|_| "Something went wrong while moving it.")?
}

fn recycle(path: &Path) -> Result<PathBuf, String> {
    let seen = Rc::new(RefCell::new(Seen::default()));
    let watcher: IFileOperationProgressSink = Watcher(seen.clone()).into();
    // SAFETY: ordinary calls on objects that live until the end of the block.
    let done = unsafe {
        (|| -> WinResult<bool> {
            let work: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            work.SetOperationFlags(
                FOFX_RECYCLEONDELETE
                    | FOFX_EARLYFAILURE
                    | FOF_NOCONFIRMATION
                    | FOF_NOERRORUI
                    | FOF_SILENT,
            )?;
            let item: IShellItem =
                SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)?;
            work.DeleteItem(&item, &watcher)?;
            work.PerformOperations()?;
            Ok(!work.GetAnyOperationsAborted()?.as_bool())
        })()
    };
    let seen = seen.borrow();
    if seen.would_delete {
        return Err(TOO_BIG.into());
    }
    match (done, &seen.moved_to) {
        (Ok(true), Some(to)) if path.symlink_metadata().is_err() => Ok(to.clone()),
        _ => Err(IN_USE.into()),
    }
}

/// Puts one item back, never over something that has taken its place since.
pub fn put_back(in_trash: &Path, from: &Path) -> Result<(), String> {
    let (source, target) = (
        HSTRING::from(in_trash.as_os_str()),
        HSTRING::from(from.as_os_str()),
    );
    // Without flags it refuses when the name is taken, or on another disk.
    // SAFETY: both strings outlive the call.
    match unsafe { MoveFileExW(&source, &target, MOVE_FILE_FLAGS(0)) } {
        Ok(()) => {
            if let Some(note) = note_for(in_trash) {
                let _ = fs::remove_file(note);
            }
            Ok(())
        }
        Err(e)
            if [ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS]
                .iter()
                .any(|taken| e.code() == taken.to_hresult()) =>
        {
            Err("Something else now has its name and place.".into())
        }
        Err(_) => Err("Open the Recycle Bin, right-click it and choose Restore.".into()),
    }
}

/// These use the real Recycle Bin, with made-up files that they clean up.
/// cargo test real_bin -- --ignored
#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::files::{home, name_before_trash};
    use std::os::windows::fs::OpenOptionsExt;

    struct Pretend(PathBuf);
    impl Pretend {
        fn new(name: &str) -> Self {
            let folder = home().unwrap().join(name);
            fs::create_dir_all(folder.join("thing/deep")).unwrap();
            for i in 0..5 {
                fs::write(folder.join(format!("thing/deep/{i}")), "made up").unwrap();
            }
            Self(folder)
        }
    }
    impl Drop for Pretend {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    #[ignore = "uses the real Recycle Bin, then cleans up"]
    fn real_bin_there_and_back() {
        let pretend = Pretend::new("acre-test-there-and-back");
        let thing = pretend.0.join("thing");
        let in_bin = to_trash(&thing).unwrap();
        assert!(!thing.exists() && in_bin.join("deep/4").exists());
        assert!(in_bin.starts_with(crate::system::files::trash_for(&home().unwrap())));
        assert_eq!(name_before_trash(&in_bin).unwrap(), "thing");
        let note = note_for(&in_bin).unwrap();
        assert!(note.exists());

        // Undo must not replace something newer with the same name.
        fs::write(&thing, "new").unwrap();
        assert!(put_back(&in_bin, &thing).is_err());
        assert_eq!(fs::read(&thing).unwrap(), b"new");
        fs::remove_file(&thing).unwrap();

        put_back(&in_bin, &thing).unwrap();
        assert!(thing.join("deep/4").exists() && !in_bin.exists() && !note.exists());
    }

    /// Network places have no Recycle Bin, so Windows would delete this for good.
    #[test]
    #[ignore = "needs an administrator, to reach this disk over the network"]
    fn real_bin_never_deletes_instead() {
        let pretend = Pretend::new("acre-test-no-bin");
        let thing = pretend.0.join("thing");
        let path = thing.display().to_string().replacen(':', "$", 1);
        let by_network = PathBuf::from(format!(r"\\localhost\{path}"));
        assert!(by_network.exists());
        assert_eq!(to_trash(&by_network).unwrap_err(), TOO_BIG);
        assert!(thing.join("deep/4").exists());
    }

    #[test]
    #[ignore = "uses the real Recycle Bin, then cleans up"]
    fn real_bin_leaves_a_folder_in_use_whole() {
        let pretend = Pretend::new("acre-test-in-use");
        let thing = pretend.0.join("thing");
        let open = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(thing.join("deep/3"))
            .unwrap();
        assert!(to_trash(&thing).is_err());
        drop(open);
        for i in 0..5 {
            assert!(thing.join(format!("deep/{i}")).exists(), "{i} went");
        }
    }
}
