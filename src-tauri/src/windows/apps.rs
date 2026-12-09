//! Finds the uninstaller that came with an app, and starts it. Acre never removes an
//! app's folder itself, because that would leave broken pieces behind.

use super::files::normalise;
use crate::rules::{Safety, Verdict, v};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SW_SHOWNORMAL};
use windows::core::{HRESULT, HSTRING, PCWSTR};
use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE};

const LISTS: [(&Key, &str); 3] = [
    (
        CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
    ),
    (
        LOCAL_MACHINE,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
    ),
    (
        LOCAL_MACHINE,
        r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    ),
];

/// The first list is this account's own.
const ONLY_ME: usize = 0;

const HAS_UNINSTALLER: Verdict = Verdict {
    app: true,
    steps: Some("Acre starts the app's own uninstaller."),
    ..v(Safety::Elsewhere, "An installed app.")
};

const SEVERAL: Verdict = Verdict {
    steps: Some("Go inside and select the one you want to uninstall."),
    ..v(Safety::Elsewhere, "A folder with installed apps in it.")
};

/// What an app told Windows when it was installed.
#[derive(Clone, Debug, Default)]
struct Entry {
    /// Which list, and its name in there.
    list: usize,
    id: String,
    name: String,
    folder: String,
    icon: String,
    command: String,
    /// Installed by Windows Installer, which removes it by its id.
    msi: bool,
    /// Part of something else, or not meant to be removed.
    hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub name: String,
    folder: PathBuf,
    program: PathBuf,
    arguments: String,
    list: usize,
    id: String,
}

/// Every app that Windows knows how to uninstall.
pub struct Installed {
    apps: Vec<App>,
    /// Folders of apps, with or without an uninstaller Acre would start.
    folders: BTreeSet<PathBuf>,
}

fn small(path: &Path) -> PathBuf {
    PathBuf::from(normalise(path).display().to_string().to_lowercase())
}

impl Installed {
    pub fn read() -> Self {
        let mut entries = vec![];
        for (list, (root, path)) in LISTS.iter().enumerate() {
            let Ok(key) = root.open(path) else { continue };
            let Ok(ids) = key.keys() else { continue };
            for id in ids {
                let Ok(app) = key.open(&id) else { continue };
                let text = |name| app.get_string(name).unwrap_or_default();
                let on = |name| app.get_u32(name).is_ok_and(|n| n != 0);
                entries.push(Entry {
                    list,
                    name: text("DisplayName"),
                    folder: text("InstallLocation"),
                    icon: text("DisplayIcon"),
                    command: text("UninstallString"),
                    msi: on("WindowsInstaller"),
                    hidden: on("SystemComponent")
                        || on("NoRemove")
                        || !text("ParentKeyName").is_empty(),
                    id,
                });
            }
        }
        Self::from(entries, |p| p.is_file())
    }

    fn from(entries: Vec<Entry>, is_file: impl Fn(&Path) -> bool) -> Self {
        let mut apps: Vec<App> = vec![];
        let mut folders = BTreeSet::new();
        for e in entries {
            if e.name.is_empty() {
                continue;
            }
            let uninstaller = split_command(&e.command, &is_file);
            let program = uninstaller.as_ref().map(|(p, _)| p.as_path());
            let Some(folder) = folder_of(&e, program) else {
                continue;
            };
            // A website installed with Edge runs from Edge's folder, for example. What's
            // there for everyone can't belong to something only this account has.
            if e.list == ONLY_ME && is_for_everyone(&folder) {
                continue;
            }
            folders.insert(small(&folder));
            if e.hidden {
                continue;
            }
            let (program, arguments) = if e.msi && is_msi_id(&e.id) {
                (msiexec(), format!("/x {}", e.id))
            } else {
                match uninstaller {
                    // One from elsewhere could be for something else.
                    Some((p, arguments)) if small(&p).starts_with(small(&folder)) => (p, arguments),
                    _ => continue,
                }
            };
            apps.push(App {
                name: e.name,
                folder,
                program,
                arguments,
                list: e.list,
                id: e.id,
            });
        }
        Self { apps, folders }
    }

    /// The app in this folder, if Acre can start its uninstaller and nothing else is
    /// installed in there or around it.
    pub fn at(&self, path: &Path) -> Option<&App> {
        let path = small(path);
        let overlaps = |f: &&PathBuf| **f != path && (f.starts_with(&path) || path.starts_with(f));
        let mut here = self.apps.iter().filter(|a| small(&a.folder) == path);
        let app = here.next()?;
        (here.next().is_none() && !self.folders.iter().any(|f| overlaps(&f))).then_some(app)
    }

    /// The same for a folder that has nothing in it besides the app's folder.
    pub fn around(&self, path: &Path) -> Option<&App> {
        let path = normalise(path);
        if !is_in_programs(&path) {
            return self.at(&path);
        }
        let mut at = path;
        for _ in 0..4 {
            if let Some(app) = self.at(&at) {
                return Some(app);
            }
            let mut inside = std::fs::read_dir(&at).ok()?;
            at = inside.next()?.ok()?.path();
            if inside.next().is_some() {
                return None;
            }
        }
        None
    }

    /// What to say about a folder, with the name of the app Acre can uninstall from it.
    pub fn judge(&self, path: &Path, before: Verdict) -> (Verdict, Option<String>) {
        if before.trashed {
            return (before, None);
        }
        let own = std::env::current_exe().unwrap_or_default();
        if small(&own).starts_with(small(path)) {
            return (before, None);
        }
        let here = small(path);
        if !before.app && !self.folders.contains(&here) {
            return (before, None);
        }
        if let Some(app) = self.around(path) {
            return (HAS_UNINSTALLER, Some(app.name.clone()));
        }
        if self.folders.contains(&here) {
            return (super::rules::APP, None);
        }
        if self.folders.iter().any(|f| f.starts_with(&here)) {
            return (SEVERAL, None);
        }
        (before, None)
    }
}

impl App {
    /// Starts the app's own uninstaller, and doesn't wait for it.
    pub fn uninstall(&self) -> Result<(), String> {
        let own = std::env::current_exe().map_err(|e| e.to_string())?;
        if small(&own).starts_with(small(&self.folder)) {
            return Err("This is Acre. Close it first, then uninstall it in Settings.".into());
        }
        let program = HSTRING::from(self.program.as_os_str());
        let arguments = HSTRING::from(&self.arguments);
        // Started inside the app's folder, it couldn't remove that folder.
        let start_in = HSTRING::from(std::env::temp_dir().as_os_str());
        let mut start = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC,
            // So a question about permission appears in front of Acre.
            // SAFETY: has no preconditions.
            hwnd: unsafe { GetForegroundWindow() },
            lpFile: PCWSTR(program.as_ptr()),
            lpParameters: PCWSTR(arguments.as_ptr()),
            lpDirectory: PCWSTR(start_in.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: every text outlives the call, and COM is turned off only if it was
        // turned on here.
        let outcome = unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let outcome = ShellExecuteExW(&mut start);
            if com.is_ok() {
                CoUninitialize();
            }
            outcome
        };
        outcome.map_err(|e| {
            if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                "Windows didn't get your permission, so nothing was removed.".into()
            } else {
                format!("Its uninstaller didn't start. {}", e.message())
            }
        })
    }

    /// Whether Windows still lists it. Uninstallers take it off the list themselves.
    pub fn is_listed(&self) -> bool {
        let (root, path) = LISTS[self.list];
        root.open(format!(r"{path}\{}", self.id)).is_ok()
    }
}

fn msiexec() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Path::new(&windows).join(r"System32\msiexec.exe")
}

/// Such as {0020F8C3-6A0A-4973-A0D7-AD235738CD50}, and nothing that could be an instruction.
fn is_msi_id(id: &str) -> bool {
    id.len() == 38
        && id.starts_with('{')
        && id.ends_with('}')
        && id[1..37]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// The program and the rest. Without quotes, a path with spaces could end at any of them.
fn split_command(command: &str, is_file: impl Fn(&Path) -> bool) -> Option<(PathBuf, String)> {
    let command = command.trim();
    let usable = |program: &str| {
        let path = Path::new(program);
        let climbs = path.components().any(|c| c == Component::ParentDir);
        (path.has_root() && !climbs && program.to_lowercase().ends_with(".exe") && is_file(path))
            .then(|| path.to_path_buf())
    };
    if let Some(rest) = command.strip_prefix('"') {
        let (program, arguments) = rest.split_once('"')?;
        return Some((usable(program)?, arguments.trim().to_owned()));
    }
    let ends = command.match_indices(' ').map(|(i, _)| i);
    ends.chain([command.len()]).find_map(|end| {
        let program = usable(&command[..end])?;
        Some((program, command[end..].trim().to_owned()))
    })
}

/// Where the app is. Many don't say, but their icon or uninstaller is in there.
fn folder_of(e: &Entry, uninstaller: Option<&Path>) -> Option<PathBuf> {
    let said = e.folder.trim().trim_matches('"').trim_end_matches('\\');
    if !said.is_empty() {
        let said = normalise(Path::new(said));
        return is_own_folder(&said).then_some(said);
    }
    let icon = e.icon.trim().trim_matches('"');
    // Can end with a comma and which icon in the file to use.
    let icon = icon.rsplit_once(',').map_or(icon, |(path, _)| path);
    let icon = Path::new(icon.trim_matches('"')).parent();
    let beside = uninstaller?.parent()?;
    let folder = match icon {
        Some(icon) if small(beside).starts_with(small(icon)) => icon,
        _ => beside,
    };
    let folder = normalise(folder);
    is_own_folder(&folder).then_some(folder)
}

/// A folder that could belong to one app, and isn't shared with anything else.
fn is_own_folder(folder: &Path) -> bool {
    let small = small(folder);
    if small.components().any(|c| c == Component::ParentDir) {
        return false;
    }
    let parts: Vec<&str> = small.iter().skip(2).filter_map(|p| p.to_str()).collect();
    // Tools share folders like .cargo.
    if parts.iter().any(|p| p.starts_with('.')) {
        return false;
    }
    !matches!(
        parts.as_slice(),
        []
            | ["windows" | "program files" | "program files (x86)" | "programdata" | "users"]
            | ["windows", ..]
            | ["program files" | "program files (x86)", "common files" | "windowsapps"]
            | ["programdata", "package cache", ..]
            | ["users", _]
            // Folders like Documents, which people fill themselves.
            | ["users", _, "desktop" | "documents" | "downloads" | "music" | "pictures" | "videos" | "onedrive"]
            | ["users", _, "appdata"]
            | ["users", _, "appdata", _]
            | ["users", _, "appdata", _, "microsoft" | "packages" | "programs" | "temp"]
            | ["users", _, "appdata", _, "microsoft", "windowsapps", ..]
    ) && small.has_root()
}

fn is_for_everyone(folder: &Path) -> bool {
    let small = small(folder);
    let top = small.iter().nth(2).and_then(|p| p.to_str());
    matches!(top, Some("program files" | "program files (x86)"))
}

/// Where a folder holds nothing but installed apps.
fn is_in_programs(path: &Path) -> bool {
    let small = small(path);
    let parts: Vec<&str> = small.iter().skip(2).filter_map(|p| p.to_str()).collect();
    matches!(
        parts.as_slice(),
        ["program files" | "program files (x86)", _, ..]
            | ["users", _, "appdata", "local", "programs", _, ..]
    )
}

/// Windows' own list, for apps that Acre can't start an uninstaller for.
pub fn open_list() -> Result<(), String> {
    super::files::explorer()
        .arg("ms-settings:appsfeatures")
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, folder: &str, command: &str) -> Entry {
        Entry {
            list: 1,
            id: name.into(),
            name: name.into(),
            folder: folder.into(),
            command: command.into(),
            ..Entry::default()
        }
    }
    fn installed(entries: Vec<Entry>) -> Installed {
        Installed::from(entries, |p| !p.ends_with("missing.exe"))
    }
    fn name_at(all: &Installed, path: &str) -> Option<String> {
        all.at(Path::new(path)).map(|a| a.name.clone())
    }

    #[test]
    fn finds_the_uninstaller_for_a_folder() {
        let all = installed(vec![
            entry(
                "Quoted",
                "\"C:\\Users\\me\\AppData\\Local\\Quoted\"",
                "\"C:\\Users\\me\\AppData\\Local\\Quoted\\uninstall.exe\"",
            ),
            entry(
                "Unquoted",
                r"C:\Program Files\Meta Trader\",
                r"C:\Program Files\Meta Trader\uninstall.exe /ask me",
            ),
            Entry {
                icon: r"C:\Program Files\Deep\app.exe,0".into(),
                ..entry("Deep", "", r#""C:\Program Files\Deep\bin\unins000.exe""#)
            },
        ]);
        for (path, name) in [
            (r"C:\Users\me\AppData\Local\Quoted", "Quoted"),
            (r"\\?\c:\program files\meta trader", "Unquoted"),
            (r"C:\Program Files\Deep", "Deep"),
        ] {
            assert_eq!(name_at(&all, path).as_deref(), Some(name));
        }
        let app = all.at(Path::new(r"C:\Program Files\Meta Trader")).unwrap();
        assert_eq!(
            app.program,
            Path::new(r"C:\Program Files\Meta Trader\uninstall.exe")
        );
        assert_eq!(app.arguments, "/ask me");
        assert_eq!(name_at(&all, r"C:\Program Files\Deep\bin"), None);
        assert_eq!(name_at(&all, r"C:\Program Files"), None);
    }

    #[test]
    fn only_starts_a_program_from_the_apps_own_folder() {
        let folder = r"C:\Users\me\AppData\Local\App";
        for command in [
            "",
            r"C:\Users\me\AppData\Local\App\missing.exe",
            r"C:\Users\me\AppData\Local\App2\uninstall.exe",
            r#""C:\Users\me\AppData\Local\App\..\Other\uninstall.exe""#,
            r"powershell -c remove",
            r"rundll32.exe x.dll,Remove",
            r"winget uninstall App",
            r"uninstall.exe",
            r#""C:\Users\me\AppData\Local\App\remove.cmd""#,
        ] {
            let all = installed(vec![entry("App", folder, command)]);
            assert_eq!(name_at(&all, folder), None, "{command}");
        }
    }

    #[test]
    fn windows_installer_is_given_only_an_id() {
        let folder = r"C:\Program Files\App";
        let msi = |id: &str| {
            installed(vec![Entry {
                id: id.into(),
                msi: true,
                ..entry("App", folder, "MsiExec.exe /I{x}")
            }])
        };
        let good = "{0020F8C3-6A0A-4973-A0D7-AD235738CD50}";
        let all = msi(good);
        let app = all.at(Path::new(folder)).unwrap();
        assert!(app.program.ends_with(r"System32\msiexec.exe"));
        assert_eq!(app.arguments, format!("/x {good}"));
        assert_eq!(name_at(&msi("{x} /quiet"), folder), None);
    }

    #[test]
    fn never_takes_a_shared_folder_for_an_app() {
        for folder in [
            r"C:\",
            r"C:\Windows",
            r"C:\Windows\System32",
            r"C:\Program Files",
            r"C:\Program Files (x86)\Common Files",
            r"C:\ProgramData\Package Cache\{1}",
            r"C:\Users\me",
            r"C:\Users\me\Documents",
            r"C:\Users\me\.cargo\bin",
            r"C:\Users\me\AppData\Local",
            r"C:\Users\me\AppData\Local\Programs",
            r"C:\Program Files\App\..",
            r"relative",
        ] {
            let all = installed(vec![entry("App", folder, &format!(r"{folder}\remove.exe"))]);
            assert!(all.folders.is_empty(), "{folder}");
        }
    }

    #[test]
    fn leaves_the_choice_to_settings_when_unsure() {
        let folder = r"C:\Program Files\PostgreSQL\18";
        let remove = |x: &str| format!(r"{folder}\{x}.exe");
        let two = installed(vec![
            entry("Database", folder, &remove("a")),
            entry("Agent", folder, &remove("b")),
        ]);
        let kept = installed(vec![Entry {
            hidden: true,
            ..entry("Needed", folder, &remove("a"))
        }]);
        let nested = installed(vec![
            entry("Photos", folder, &remove("a")),
            entry("Drive", &format!(r"{folder}\2.0"), &remove(r"2.0\b")),
        ]);
        for all in [two, kept, nested] {
            let (verdict, name) = all.judge(Path::new(folder), v(Safety::Keep, ""));
            assert!(verdict.app && name.is_none() && !verdict.safety.can_trash());
        }
    }

    #[test]
    fn a_website_in_edge_is_not_edge() {
        let edge = r"C:\Program Files (x86)\Microsoft\Edge\Application";
        let all = installed(vec![Entry {
            list: ONLY_ME,
            ..entry(
                "Website",
                "",
                &format!(r#""{edge}\msedge.exe" --app-launch"#),
            )
        }]);
        assert_eq!(name_at(&all, edge), None);
    }

    #[test]
    fn never_offers_to_uninstall_acre() {
        let own = std::env::current_exe().unwrap();
        let folder = own.parent().unwrap().display().to_string();
        let all = installed(vec![entry("Acre", &folder, &own.display().to_string())]);
        let app = all.at(Path::new(&folder)).unwrap();
        assert!(app.uninstall().unwrap_err().contains("This is Acre"));
        let (verdict, name) = all.judge(Path::new(&folder), v(Safety::Keep, ""));
        assert!(!verdict.app && name.is_none());
    }

    const PRETEND: &str = "Acre Uninstall Test";

    /// cargo test pretend_install -- --ignored
    #[test]
    #[ignore = "installs a made-up app, for trying Uninstall by hand"]
    fn pretend_install() {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        let folder = local.join("Programs").join(PRETEND);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("data"), vec![1u8; 3_000_000]).unwrap();
        let own = std::env::current_exe().unwrap();
        std::fs::copy(&own, folder.join("uninstall.exe")).unwrap();
        let manifest = own.with_extension("exe.manifest");
        if manifest.exists() {
            std::fs::copy(manifest, folder.join("uninstall.exe.manifest")).unwrap();
        }
        let key = CURRENT_USER
            .create(format!(r"{}\{PRETEND}", LISTS[ONLY_ME].1))
            .unwrap();
        let command = format!(
            "\"{}\" --ignored --exact system::apps::tests::pretend_uninstaller",
            folder.join("uninstall.exe").display()
        );
        key.set_string("DisplayName", PRETEND).unwrap();
        key.set_string("UninstallString", command).unwrap();
    }

    /// Does nothing unless it was started from the made-up app's own folder.
    #[test]
    #[ignore = "only the uninstaller of the made-up app above"]
    #[allow(clippy::zombie_processes, reason = "it has to outlive this program")]
    fn pretend_uninstaller() {
        let own = std::env::current_exe().unwrap();
        let folder = own.parent().unwrap();
        assert!(folder.ends_with(Path::new("Programs").join(PRETEND)));
        std::thread::sleep(std::time::Duration::from_secs(3));
        CURRENT_USER
            .open(LISTS[ONLY_ME].1)
            .unwrap()
            .remove_tree(PRETEND)
            .unwrap();
        std::fs::remove_file(folder.join("data")).unwrap();
        // Like real ones, it can't delete itself while it's running.
        let wait = std::path::absolute(std::env::temp_dir()).unwrap();
        std::os::windows::process::CommandExt::raw_arg(
            std::process::Command::new("cmd").current_dir(wait),
            format!(
                "/c ping -n 4 127.0.0.1 >nul & rd /s /q \"{}\"",
                folder.display()
            ),
        )
        .spawn()
        .unwrap();
    }

    /// cargo test real_uninstall -- --ignored
    #[test]
    #[ignore = "installs and uninstalls a made-up app"]
    fn real_uninstall() {
        pretend_install();
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        let folder = local.join("Programs").join(PRETEND);
        let all = Installed::read();
        let (verdict, name) = all.judge(&folder, v(Safety::Keep, ""));
        assert!(verdict.app && name.as_deref() == Some(PRETEND));
        let app = all.around(&folder).unwrap();
        assert!(app.is_listed());
        app.uninstall().unwrap();
        let start = std::time::Instant::now();
        while app.is_listed() || folder.exists() {
            assert!(start.elapsed().as_secs() < 30, "still there");
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }

    /// cargo test real_apps -- --ignored --nocapture
    #[test]
    #[ignore = "prints which apps on this PC could be uninstalled"]
    fn real_apps() {
        let all = Installed::read();
        for app in &all.apps {
            let only = all.at(&app.folder).is_some();
            println!(
                "{} {} | {} | {} {}",
                if only { "yes" } else { "two" },
                app.name,
                app.folder.display(),
                app.program.display(),
                app.arguments
            );
        }
        for folder in &all.folders {
            if !all.apps.iter().any(|a| small(&a.folder) == *folder) {
                println!("settings | {}", folder.display());
            }
        }
        for maker in std::fs::read_dir(r"C:\Program Files").unwrap().flatten() {
            if let Some(app) = all.around(&maker.path()) {
                println!("around {} | {}", maker.path().display(), app.name);
            }
        }
    }
}
