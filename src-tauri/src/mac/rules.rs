//! What's in a Mac's folders, and what may be cleared. `crate::rules` asks these first.

use crate::rules::{Facts, Safety, Verdict, elsewhere, v};
use std::path::Path;

pub const APP: Verdict = Verdict {
    safety: Safety::Yours,
    reason: "An app. If you uninstall it, its settings and data stay on your Mac.",
    steps: None,
    app: true,
    trashed: false,
};

pub const TRASH: &str = "Things you've thrown away. They still use space.";

const SIMULATOR_SYSTEM: Verdict = elsewhere(
    "The iPhone or iPad system that Xcode's simulator runs.",
    "In Xcode, open Settings, then Components, and delete the versions you don't use.",
);

const STANDARD_FOLDERS: &[&str] = &[
    "Desktop",
    "Documents",
    "Downloads",
    "Movies",
    "Music",
    "Pictures",
    "Public",
    "Applications",
    "Developer",
    "Library",
];

/// A rule for something outside the home folder, where only whole apps can be removed.
pub fn outside(path: &Path, facts: Facts) -> Option<Verdict> {
    let parts: Vec<&str> = path.iter().skip(1).filter_map(|p| p.to_str()).collect();
    match parts.as_slice() {
        ["Applications", "Safari.app"] => Some(v(Safety::Keep, "Safari is part of macOS.")),
        ["Applications", app] | ["Applications", _, app]
            if facts.is_dir && app.ends_with(".app") =>
        {
            Some(APP)
        }
        ["Library", "Developer", "CoreSimulator"]
        | [
            "System",
            "Library",
            "AssetsV2",
            "com_apple_MobileAsset_iOSSimulatorRuntime",
        ] => Some(SIMULATOR_SYSTEM),
        ["usr", "local", "Cellar"] | ["opt", "homebrew"] => Some(elsewhere(
            "Tools installed with Homebrew.",
            "In Terminal, type brew list to see them, then brew uninstall and a name.",
        )),
        _ => None,
    }
}

/// A rule for something in the home folder. `parts` is the path from there, never empty.
pub fn inside_home(parts: &[&str], _path: &Path, facts: Facts, _now: i64) -> Option<Verdict> {
    use Safety::{Check, Keep, Safe};
    let name = *parts.last()?;
    if name.ends_with(".photoslibrary") {
        return Some(elsewhere(
            "Your photo library.",
            "Delete photos in the Photos app, then empty its Recently Deleted album.",
        ));
    }
    if name.ends_with(".musiclibrary") || name.ends_with(".tvlibrary") {
        return Some(elsewhere(
            "A media library.",
            "Remove downloads in the Music or TV app.",
        ));
    }
    Some(match parts {
        ["Applications", app] if facts.is_dir && app.ends_with(".app") => APP,
        ["Library", "Mobile Documents" | "CloudStorage"] => elsewhere(
            "Files synced with the cloud. Deleting one here deletes it everywhere.",
            "In Finder, right-click a file and choose Remove Download. It stays in the cloud.",
        ),
        ["Library", "Group Containers", x] if x.ends_with(".orbstack") => elsewhere(
            "Everything inside OrbStack: containers, images and volumes.",
            "Delete what you don't need in OrbStack. Volumes can hold databases, so check them first.",
        ),
        ["Library", "Containers", "com.docker.docker"] => elsewhere(
            "Everything inside Docker: containers, images and volumes.",
            "Delete what you don't need in Docker. Volumes can hold databases, so check them first.",
        ),
        ["Library", "Android", "sdk"] => elsewhere(
            "Android versions and tools for building Android apps.",
            "In Android Studio's settings, search for Android SDK and untick versions you don't use.",
        ),
        ["Library", "Application Support", "Google", "Chrome"] => elsewhere(
            "Chrome's profiles, website data and extensions.",
            "In Chrome, delete browsing data in Settings and remove profiles you no longer use.",
        ),
        ["Library", "Caches", x] if x.starts_with("com.apple.") || *x == "CloudKit" => {
            v(Keep, "A cache macOS manages by itself.")
        }
        ["Library", "Caches", _] => v(
            Safe,
            "App cache. The app rebuilds it when needed. Quit the app first.",
        ),
        ["Library", "Logs", _] => v(Safe, "Old log files."),
        ["Library", "Developer", "Xcode", "DerivedData", _] => {
            v(Safe, "Xcode build files. Xcode rebuilds them.")
        }
        ["Library", "Developer", "Xcode", "iOS DeviceSupport", _] => {
            v(Safe, "Xcode copies this again when you connect the device.")
        }
        ["Library", "Developer", "Xcode", "Archives", _] => {
            v(Check, "Builds of your apps. Keep any you have released.")
        }
        ["Library", "Developer", "CoreSimulator"] => elsewhere(
            "Pretend iPhones and iPads for testing apps.",
            "In Xcode, open Window, then Devices and Simulators, and delete the ones you don't use.",
        ),
        ["Library", "Application Support", "MobileSync", "Backup", _] => {
            v(Check, "An iPhone or iPad backup. It may be your only one.")
        }
        ["Library", "pnpm", "store"] => v(
            Check,
            "Shared pnpm packages. Projects may need to download them again.",
        ),
        _ => return None,
    })
}

/// Whether the folders above belong to an app or tool, which would break without
/// the packages it carries.
pub fn in_tool(above: &[&str]) -> bool {
    above.iter().any(|p| p.ends_with(".app"))
        || matches!(above.first(), Some(&("Library" | "Applications")))
}

/// `lower` is the file's name in small letters, and `above` the folders it's in.
pub fn is_installer(lower: &str, _above: &[&str]) -> bool {
    [".dmg", ".pkg", ".iso", ".xip"]
        .iter()
        .any(|e| lower.ends_with(e))
}

/// Outside the home folder, when no rule matched.
pub fn fallback_outside(path: &Path) -> Verdict {
    let top = path
        .iter()
        .nth(1)
        .and_then(|p| p.to_str())
        .unwrap_or_default();
    v(
        Safety::Keep,
        match top {
            "Applications" => "The folder your apps are in. Open it and choose an app.",
            "private" => "macOS's working area: temporary files, logs and databases.",
            "Library" => "Files that apps share between everyone who uses this Mac.",
            "Users" => "Home folders. Open yours to see your files.",
            _ => "Part of macOS.",
        },
    )
}

/// In the home folder, when no rule matched and it isn't simply the person's own.
pub fn fallback_home(parts: &[&str]) -> Option<Verdict> {
    match parts {
        [one] if STANDARD_FOLDERS.contains(one) => Some(v(
            Safety::Keep,
            "A standard Mac folder. Open it and choose items inside.",
        )),
        ["Library", ..] => Some(v(Safety::Keep, "Data and settings your apps depend on.")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Rules;
    use crate::rules::testing::{NOW, dir, file};

    fn fake() -> Rules {
        Rules::new("/Users/me".into(), None, NOW)
    }
    fn safety(path: &str) -> Safety {
        fake().verdict(Path::new(path), dir()).safety
    }

    #[test]
    fn refuses_system_home_and_standard_folders() {
        for p in [
            "/",
            "/System",
            "/Applications/Safari.app",
            "/Users",
            "/Users/me",
            "/Users/other/file",
            "/Users/me/Documents",
            "/Users/me/Library",
            "/Users/me/Library/Caches",
            "/Users/me/Library/Keychains",
            "/Users/me/Library/Keychains/login.keychain-db",
            "/Users/me/Library/Application Support/Slack",
            "/Users/me/.ssh",
            "/Users/me/.ssh/id",
            "/Users/me/.zshrc",
            "/Users/me/.Trash/x",
            "/Users/me/code/app/.git",
            "/Users/me/code/app/.git/objects",
            "/Users/me/Pictures/P.photoslibrary/originals",
            "/Users/me/Library/Mobile Documents/x",
            "/Users/me/Library/Caches/com.apple.Safari",
        ] {
            assert!(!safety(p).can_trash(), "{p}");
        }
    }

    #[test]
    fn outside_home_only_whole_apps_can_go() {
        let of = |p: &str| fake().verdict(Path::new(p), dir());
        for p in [
            "/Applications/Rider.app",
            "/Applications/Tools/Rider.app",
            "/System/Volumes/Data/Applications/Rider.app",
            "/Users/me/Applications/Rider.app",
        ] {
            assert!(of(p).app && of(p).safety.can_trash(), "{p}");
            let inside = of(&format!("{p}/Contents/Helper.app"));
            assert!(!inside.app && !inside.safety.can_trash(), "{p}");
        }
        for p in [
            "/Applications",
            "/Applications/Safari.app",
            "/Applications/Tools",
            "/Applications/A/B/C.app",
            "/System/Applications/Mail.app",
            "/System/Library/CoreServices/Finder.app",
            "/Users/other/Applications/Rider.app",
            "/Library/Developer/CoreSimulator",
            "/private/var/db",
            "/usr/local/Cellar/git",
        ] {
            assert!(!of(p).safety.can_trash(), "{p}");
        }
        let acre = Rules::new(
            "/Users/me".into(),
            Some("/Applications/Acre.app/Contents/MacOS/acre".into()),
            NOW,
        );
        let own = acre.verdict(Path::new("/Applications/Acre.app"), dir());
        assert_eq!(own.safety, Safety::Keep);
    }

    #[test]
    fn things_in_the_trash_are_never_moved_to_the_trash() {
        for p in [
            "/Users/me/.Trash",
            "/Users/me/.Trash/Old.app",
            "/Users/me/.Trash/a/node_modules",
        ] {
            let found = fake().verdict(Path::new(p), dir());
            assert!(
                found.trashed && !found.app && !found.safety.can_trash(),
                "{p}"
            );
        }
        assert!(!fake().verdict(Path::new("/Users/me/code"), dir()).trashed);
    }

    #[test]
    fn explains_how_to_remove_what_acre_cannot() {
        for p in [
            "/Users/me/.ollama/models/blobs",
            "/Users/me/Library/Group Containers/ABC.dev.orbstack/data",
            "/Users/me/Library/Android/sdk",
            "/System/Library/AssetsV2/com_apple_MobileAsset_iOSSimulatorRuntime/x",
        ] {
            let found = fake().verdict(Path::new(p), dir());
            assert_eq!(found.safety, Safety::Elsewhere, "{p}");
            assert!(found.steps.is_some(), "{p}");
        }
    }

    #[test]
    fn refuses_paths_that_climb() {
        assert_eq!(
            safety("/Users/me/Library/Caches/x/../../Keychains"),
            Safety::Keep
        );
    }

    #[test]
    fn a_similar_username_is_not_home() {
        assert_eq!(safety("/Users/me2/Library/Caches/x"), Safety::Keep);
    }

    #[test]
    fn caches_are_safe_at_any_depth() {
        assert_eq!(safety("/Users/me/Library/Caches/Homebrew"), Safety::Safe);
        assert_eq!(
            safety("/Users/me/Library/Caches/Homebrew/downloads/a"),
            Safety::Safe
        );
        assert_eq!(
            safety("/System/Volumes/Data/Users/me/Library/Caches/Homebrew"),
            Safety::Safe
        );
        assert_eq!(safety("/Users/me/.cache/huggingface"), Safety::Check);
    }

    #[test]
    fn old_and_large_files_are_check_first() {
        let r = fake();
        let of = |p: &str, f| r.verdict(Path::new(p), f).safety;
        assert_eq!(of("/Users/me/Downloads/a.DMG", file(5, 1)), Safety::Check);
        assert_eq!(of("/Users/me/Downloads/a.txt", file(5, 1)), Safety::Yours);
        assert_eq!(of("/Users/me/Downloads/a.txt", file(5, 200)), Safety::Check);
        assert_eq!(
            of("/Users/me/Movies/a.mov", file(600_000_000, 400)),
            Safety::Check
        );
        assert_eq!(
            of("/Users/me/Movies/a.mov", file(600_000_000, 30)),
            Safety::Yours
        );
    }
}
