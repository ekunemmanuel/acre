//! What's in a Windows PC's folders, and what may be cleared. `crate::rules` asks these first.

use crate::rules::{Facts, Safety, Verdict, elsewhere, v};
use std::path::Path;

pub const TRASH: &str = "Things you've thrown away. They still use space.";

const DAY: i64 = 86_400;

/// For an app whose own uninstaller `apps` can't find or tell apart.
pub const APP: Verdict = Verdict {
    app: true,
    ..elsewhere(
        "An installed app.",
        "Open Settings, then Apps, then Installed apps, and uninstall it there.",
    )
};

const UPDATES: Verdict = elsewhere(
    "Files left over from Windows updates.",
    "Open Settings, then System, then Storage, then Temporary files, and clear it there.",
);

const SYNCED: Verdict = elsewhere(
    "Files synced with OneDrive. Deleting one here deletes it everywhere.",
    "In File Explorer, right-click a file and choose Free up space. It stays in the cloud.",
);

const VIRTUAL_DISK: Verdict = elsewhere(
    "The whole disk of a virtual computer, such as Docker, Linux or VirtualBox.",
    "Delete what you don't need in the app that made it. It can hold databases, so check first.",
);

const PACKAGES: Verdict = v(
    Safety::Safe,
    "Downloaded packages. They download again when needed.",
);

const APP_CACHE: Verdict = v(
    Safety::Safe,
    "App cache. The app rebuilds it when needed. Close the app first.",
);

const STANDARD_FOLDERS: &[&str] = &[
    "3D Objects",
    "AppData",
    "Contacts",
    "Desktop",
    "Documents",
    "Downloads",
    "Favorites",
    "Links",
    "Music",
    "Pictures",
    "Saved Games",
    "Searches",
    "Videos",
];

const VIRTUAL_DISKS: &[&str] = &[".vhdx", ".vhd", ".vdi", ".vmdk", ".qcow2"];

/// The path from the top of its disk.
fn from_top(path: &Path) -> Vec<&str> {
    path.iter().skip(2).filter_map(|p| p.to_str()).collect()
}

/// A rule for something outside the home folder, where nothing can be removed.
pub fn outside(path: &Path, facts: Facts) -> Option<Verdict> {
    match from_top(path).as_slice() {
        ["Windows.old" | "$Windows.~BT" | "$WINDOWS.~BT" | "$WinREAgent"]
        | ["Windows", "SoftwareDistribution"] => Some(UPDATES),
        ["Program Files" | "Program Files (x86)", app]
            if facts.is_dir
                && !app.starts_with("Windows")
                && !matches!(*app, "Common Files" | "ModifiableWindowsApps") =>
        {
            Some(APP)
        }
        _ => None,
    }
}

/// A rule for something in the home folder. `parts` is the path from there, never empty.
pub fn inside_home(parts: &[&str], path: &Path, facts: Facts, now: i64) -> Option<Verdict> {
    use Safety::{Check, Keep, Safe};
    let lower = parts.last()?.to_ascii_lowercase();
    if !facts.is_dir {
        if VIRTUAL_DISKS.iter().any(|e| lower.ends_with(e)) {
            return Some(VIRTUAL_DISK);
        }
        if lower.ends_with(".pst") || lower.ends_with(".ost") {
            return Some(elsewhere(
                "A file where Outlook keeps your mail.",
                "Remove mail or accounts you don't need in Outlook.",
            ));
        }
        if parts.len() == 1 && lower.starts_with("ntuser") {
            return Some(v(Keep, "Your Windows settings."));
        }
    }
    let beside = |name: &str| path.with_file_name(name).is_file();
    Some(match parts {
        [one] if *one == "OneDrive" || one.starts_with("OneDrive - ") => SYNCED,
        ["VirtualBox VMs"] => elsewhere(
            "Virtual computers made with VirtualBox.",
            "In VirtualBox, right-click one, choose Remove, then Delete all files.",
        ),
        ["scoop"] => elsewhere(
            "Tools installed with Scoop.",
            "In Terminal, type scoop list to see them, then scoop uninstall and a name.",
        ),
        ["anaconda3" | "miniconda3"] => APP,
        ["npm-cache"] if path.join("_cacache").is_dir() => PACKAGES,
        [".nuget", "packages"] | ["go", "pkg", "mod"] => PACKAGES,

        ["AppData", "Local", "Temp", _] => temporary(path, facts, now),
        ["AppData", "Local", "Docker"] => elsewhere(
            "Everything inside Docker: containers, images and volumes.",
            "Delete what you don't need in Docker. Volumes can hold databases, so check them first.",
        ),
        ["AppData", "Local", "wsl"] => elsewhere(
            "Linux systems that run inside Windows, with all their files.",
            "In Terminal, type wsl --list to see them. Removing one deletes everything in it.",
        ),
        ["AppData", "Local", "Android", "Sdk"] => elsewhere(
            "Android versions and tools for building Android apps.",
            "In Android Studio's settings, search for Android SDK and untick versions you don't use.",
        ),
        ["AppData", "Local", "Programs", _] if facts.is_dir => APP,
        ["AppData", "Local", "npm-cache" | "pnpm-cache"]
        | ["AppData", "Local", "pip", "cache"]
        | ["AppData", "Local", "uv", "cache"]
        | ["AppData", "Local", "Yarn", "Cache"]
        | ["AppData", "Local", "Pub", "Cache"]
        | ["AppData", "Local", "NuGet", "v3-cache"]
        | ["AppData", "Local", "electron" | "electron-builder", "Cache"] => PACKAGES,
        ["AppData", "Local", "pnpm", "store"] => v(
            Check,
            "Shared pnpm packages. Projects may need to download them again.",
        ),
        ["AppData", "Local", "ms-playwright"] => v(
            Check,
            "Browsers for testing websites. Playwright can download them again.",
        ),
        ["AppData", "Local", "CrashDumps"] => {
            v(Safe, "Notes from programs that crashed, for their makers.")
        }
        ["AppData", "Local", "D3DSCache"] => {
            v(Safe, "Graphics cache. Windows rebuilds it when needed.")
        }
        ["AppData", "Local", x] if facts.is_dir && x.ends_with("-updater") => v(
            Safe,
            "An update an app already downloaded. It downloads the next one by itself.",
        ),
        [
            "AppData",
            "Local",
            "Google" | "Microsoft" | "BraveSoftware",
            "Chrome" | "Edge" | "Brave-Browser",
            "User Data",
            _,
            "Cache" | "Code Cache" | "GPUCache",
        ] => v(
            Safe,
            "Browser cache. Websites load a little slower once. Close the browser first.",
        ),
        // Apps built like a browser keep this file beside their cache.
        [
            "AppData",
            "Roaming",
            _,
            "Cache" | "Code Cache" | "GPUCache" | "CachedData",
        ] if beside("Local State") => APP_CACHE,
        _ => return None,
    })
}

/// Windows' own clean-up also waits a week. Something just unpacked can be in use and
/// still look old by its files, so the day it arrived counts too.
fn temporary(path: &Path, facts: Facts, now: i64) -> Verdict {
    let arrived = path
        .symlink_metadata()
        .and_then(|m| m.created())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(now, |d| d.as_secs() as i64);
    // For something further inside this counts as now, so only the whole thing can go.
    let changed = facts.modified;
    if now - arrived.max(changed) > 7 * DAY {
        v(Safety::Safe, "Temporary files, left alone for over a week.")
    } else {
        v(
            Safety::Keep,
            "Temporary files from the last week. A program may still be using them.",
        )
    }
}

/// Whether the folders above belong to an app or tool, which would break without
/// the packages it carries.
pub fn in_tool(above: &[&str]) -> bool {
    above.first() == Some(&"AppData")
        // Apps that were only unpacked, not installed.
        || above.contains(&"resources")
}

/// `lower` is the file's name in small letters, and `above` the folders it's in.
pub fn is_installer(lower: &str, above: &[&str]) -> bool {
    [".msi", ".msix", ".msixbundle", ".appx", ".iso", ".dmg"]
        .iter()
        .any(|e| lower.ends_with(e))
        // Elsewhere, a program could be one that's used as it is.
        || (above == ["Downloads"] && lower.ends_with(".exe"))
}

/// Outside the home folder, when no rule matched.
pub fn fallback_outside(path: &Path) -> Verdict {
    let keep = |reason| v(Safety::Keep, reason);
    match from_top(path).as_slice() {
        [] => keep("The whole disk. Open it to see what's inside."),
        ["Windows", ..] => keep("Windows itself."),
        ["Program Files" | "Program Files (x86)", ..] => {
            keep("The folder your apps are in. Open it to see them.")
        }
        ["ProgramData", ..] => keep("Files that apps share between everyone who uses this PC."),
        ["Users", ..] => keep("Home folders. Open yours to see your files."),
        ["hiberfil.sys"] => keep("Where Windows keeps your open work while the PC hibernates."),
        ["pagefile.sys" | "swapfile.sys"] => keep("Extra memory that Windows keeps on the disk."),
        [x, ..]
            if x.starts_with('$')
                || x.ends_with(".sys")
                || matches!(
                    *x,
                    "System Volume Information"
                        | "Recovery"
                        | "PerfLogs"
                        | "Boot"
                        | "EFI"
                        | "inetpub"
                        | "bootmgr"
                        | "OneDriveTemp"
                ) =>
        {
            keep("Part of Windows.")
        }
        _ => elsewhere(
            "Outside your home folder, where Acre only looks.",
            "If you know you don't need it, use Show in File Explorer and delete it there.",
        ),
    }
}

/// In the home folder, when no rule matched and it isn't simply the person's own.
pub fn fallback_home(parts: &[&str]) -> Option<Verdict> {
    match parts {
        [one] if STANDARD_FOLDERS.contains(one) => Some(v(
            Safety::Keep,
            "A standard Windows folder. Open it and choose items inside.",
        )),
        ["AppData", ..] => Some(v(Safety::Keep, "Data and settings your apps depend on.")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Rules;
    use crate::rules::testing::{NOW, dir, file};
    use crate::system::files::{normalise, trash_for};
    use std::fs;
    use std::os::windows::fs::FileTimesExt;
    use std::time::{Duration, UNIX_EPOCH};

    const HOME: &str = r"C:\Users\me";

    fn of(path: &str, facts: Facts) -> Verdict {
        Rules::new(HOME.into(), None, NOW).verdict(Path::new(path), facts)
    }

    #[test]
    fn refuses_system_home_and_standard_folders() {
        for p in [
            r"C:\",
            r"C:\Windows",
            r"C:\Windows\System32\drivers",
            r"C:\Windows.old",
            r"C:\Program Files",
            r"C:\Program Files\Editor",
            r"C:\Program Files\Editor\node_modules",
            r"C:\Program Files (x86)\Common Files",
            r"C:\ProgramData\x",
            r"C:\Users",
            r"C:\Users\me",
            r"C:\Users\me2\AppData\Local\npm-cache",
            r"C:\Users\Public\x",
            r"C:\work\databases",
            r"D:\films\x",
            r"\\server\share\x",
            r"C:\Users\me\Documents",
            r"C:\Users\me\AppData",
            r"C:\Users\me\AppData\Local",
            r"C:\Users\me\AppData\Local\Temp",
            r"C:\Users\me\AppData\Roaming\Microsoft\Credentials",
            r"C:\Users\me\AppData\Local\Google\Chrome\User Data\Default",
            r"C:\Users\me\AppData\Local\Docker\wsl",
            r"C:\Users\me\AppData\Local\wsl\{1}",
            r"C:\Users\me\AppData\Local\Programs\Editor",
            r"C:\Users\me\AppData\Roaming\Editor\Cache",
            r"C:\Users\me\OneDrive\x",
            r"C:\Users\me\OneDrive - Work\x",
            r"C:\Users\me\VirtualBox VMs\x",
            r"C:\Users\me\.ssh\id",
            r"C:\Users\me\code\app\.git\objects",
            r"C:\Users\me\AppData\Local\npm-cache\..\..\Roaming",
        ] {
            for p in [p.to_string(), format!(r"\\?\{p}")] {
                assert!(!of(&p, dir()).safety.can_trash(), "{p}");
            }
        }
        for p in [
            r"C:\pagefile.sys",
            r"C:\Users\me\NTUSER.DAT",
            r"C:\Users\me\Documents\mail.pst",
            r"C:\Users\me\Documents\machine.VHDX",
            r"C:\Users\me\AppData\Local\Packages\Linux\LocalState\ext4.vhdx",
        ] {
            assert!(!of(p, file(5, 900)).safety.can_trash(), "{p}");
        }
    }

    #[test]
    fn caches_are_safe_at_any_depth() {
        for p in [
            r"C:\Users\me\AppData\Local\npm-cache",
            r"C:\Users\me\AppData\Local\npm-cache\_cacache\x",
            r"\\?\C:\Users\me\AppData\Local\npm-cache",
            r"c:\Users\me\AppData\Local\pip\cache",
            r"C:\Users\me\AppData\Local\Google\Chrome\User Data\Default\Code Cache\js",
            r"C:\Users\me\AppData\Local\editor-updater",
            r"C:\Users\me\.cargo\registry",
        ] {
            assert_eq!(of(p, dir()).safety, Safety::Safe, "{p}");
        }
    }

    #[test]
    fn the_recycle_bin_is_emptied_and_never_moved() {
        let bin = trash_for(Path::new(HOME)).display().to_string();
        for p in [bin.clone(), format!(r"{bin}\$RABCDEF\node_modules")] {
            let found = of(&p, dir());
            assert!(found.trashed && !found.safety.can_trash(), "{p}");
        }
        let others = of(r"C:\$Recycle.Bin\S-1-5-18\x", dir());
        assert!(!others.trashed && !others.safety.can_trash());
    }

    #[test]
    fn an_app_cache_needs_to_look_like_one() {
        let tmp = tempfile::tempdir().unwrap();
        let home = normalise(&tmp.path().canonicalize().unwrap());
        let app = home.join(r"AppData\Roaming\App");
        fs::create_dir_all(app.join("Cache")).unwrap();
        let of = || Rules::new(home.clone(), None, NOW).verdict(&app.join("Cache"), dir());
        assert_eq!(of().safety, Safety::Keep);
        fs::write(app.join("Local State"), "{}").unwrap();
        assert_eq!(of().safety, Safety::Safe);
    }

    #[test]
    fn temporary_files_have_to_be_a_week_old() {
        let tmp = tempfile::tempdir().unwrap();
        let home = normalise(&tmp.path().canonicalize().unwrap());
        let file_path = home.join(r"AppData\Local\Temp\x");
        fs::create_dir_all(file_path.parent().unwrap()).unwrap();
        let made = fs::File::create(&file_path).unwrap();
        let of = |arrived: i64, changed: i64| {
            let at = |days: i64| UNIX_EPOCH + Duration::from_secs((NOW - days * DAY) as u64);
            made.set_times(fs::FileTimes::new().set_created(at(arrived)))
                .unwrap();
            Rules::new(home.clone(), None, NOW)
                .verdict(&file_path, file(5, changed))
                .safety
        };
        assert_eq!(of(30, 30), Safety::Safe);
        assert_eq!(of(30, 1), Safety::Keep);
        // Unpacked today, with old files inside.
        assert_eq!(of(0, 900), Safety::Keep);
    }

    #[test]
    fn installers_and_old_files_are_check_first() {
        for (p, facts, expected) in [
            (r"Downloads\Setup.EXE", file(5, 1), Safety::Check),
            (r"Documents\tool.exe", file(5, 1), Safety::Yours),
            (r"Documents\app.msi", file(5, 1), Safety::Check),
            (r"Downloads\a.txt", file(5, 1), Safety::Yours),
            (r"Downloads\a.txt", file(5, 200), Safety::Check),
            (r"Videos\a.mp4", file(600_000_000, 400), Safety::Check),
            (r"Videos\a.mp4", file(600_000_000, 30), Safety::Yours),
        ] {
            assert_eq!(of(&format!(r"{HOME}\{p}"), facts).safety, expected, "{p}");
        }
    }
}
