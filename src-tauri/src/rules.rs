//! Decides what may be cleared. Nothing reaches the Trash without passing through here.
//!
//! What applies on every computer is here. Each system's own folders are in its
//! `rules` file. The default is cautious: app data and hidden folders are "keep"
//! unless a rule says they can be recreated.

use crate::system::{self, files::normalise};
use serde::Serialize;
use std::path::{Component, Path, PathBuf};

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Safety {
    /// Can be recreated or downloaded again.
    Safe,
    /// Probably clutter, but only the user can tell.
    Check,
    /// The user's own file or app. No opinion.
    Yours,
    /// Can go, but only from the app or tool that owns it.
    Elsewhere,
    /// The system or an app needs it.
    Keep,
}

impl Safety {
    /// Lists what is allowed, so anything added later is refused by default.
    pub fn can_trash(self) -> bool {
        matches!(self, Safety::Safe | Safety::Check | Safety::Yours)
    }
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Verdict {
    pub safety: Safety,
    pub reason: &'static str,
    /// How to remove it the right way, when Acre can't.
    pub steps: Option<&'static str>,
    /// A whole app, which is uninstalled and not just moved.
    pub app: bool,
    /// The Trash, or something in it.
    pub trashed: bool,
}

pub const fn v(safety: Safety, reason: &'static str) -> Verdict {
    Verdict {
        safety,
        reason,
        steps: None,
        app: false,
        trashed: false,
    }
}

pub const fn elsewhere(reason: &'static str, steps: &'static str) -> Verdict {
    Verdict {
        safety: Safety::Elsewhere,
        reason,
        steps: Some(steps),
        app: false,
        trashed: false,
    }
}

const TRASH: Verdict = Verdict {
    steps: Some("Go inside to delete things one by one, or empty it all at once."),
    trashed: true,
    ..v(Safety::Elsewhere, system::rules::TRASH)
};

const IN_TRASH: Verdict = Verdict {
    trashed: true,
    ..v(
        Safety::Elsewhere,
        "It still uses space until you delete it.",
    )
};

const PART_OF_APP: Verdict = elsewhere(
    "One piece of an app. Removing it alone would break the app.",
    "Go back up, select the app itself and uninstall all of it.",
);

#[derive(Clone, Copy)]
pub struct Facts {
    pub is_dir: bool,
    pub size: u64,
    /// Seconds since 1970 of the newest change inside.
    pub modified: i64,
}

pub struct Rules {
    home: PathBuf,
    trash: PathBuf,
    own_exe: Option<PathBuf>,
    now: i64,
}

const DAY: i64 = 86_400;

/// Large downloads that happen to live in a cache folder.
const MODEL_CACHES: &[&str] = &["huggingface", "torch", "whisper", "lm-studio", "ollama"];

const JS_BUILD: &[&str] = &[
    ".next",
    ".nuxt",
    ".turbo",
    ".svelte-kit",
    ".parcel-cache",
    ".output",
];

impl Rules {
    pub fn new(home: PathBuf, own_exe: Option<PathBuf>, now: i64) -> Self {
        Self {
            trash: system::files::trash_for(&home),
            home,
            own_exe,
            now,
        }
    }

    pub fn for_this_computer() -> Option<Self> {
        let real = |p: PathBuf| p.canonicalize().ok().map(|p| normalise(&p));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        Some(Self::new(
            real(system::files::home()?)?,
            std::env::current_exe().ok().and_then(real),
            now,
        ))
    }

    pub fn is_trash(&self, path: &Path) -> bool {
        normalise(path) == self.trash
    }

    /// Full answer for one path, including rules inherited from the folders above it.
    pub fn verdict(&self, path: &Path, facts: Facts) -> Verdict {
        let path = normalise(path);
        if path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        {
            return v(Safety::Keep, "Acre couldn't work out where this is.");
        }
        let found = self.look_up(&path, facts);
        // Only said when it's the reason. The home folder is kept anyway.
        if found.safety.can_trash()
            && let Some(blocked) = self.in_use(&path)
        {
            return blocked;
        }
        found
    }

    fn look_up(&self, path: &Path, facts: Facts) -> Verdict {
        let start = if path.starts_with(&self.home) {
            self.home.clone()
        } else {
            // The top of the disk it's on.
            path.ancestors().last().unwrap_or(path).to_path_buf()
        };
        let parts: Vec<_> = path
            .strip_prefix(&start)
            .map(|rel| rel.components().collect())
            .unwrap_or_default();
        let mut prefix = start;
        for (i, part) in parts.iter().enumerate() {
            prefix.push(part);
            let last = i + 1 == parts.len();
            let f = if last {
                facts
            } else {
                Facts {
                    is_dir: true,
                    size: 0,
                    modified: self.now,
                }
            };
            if let Some(found) = self.rule_here(&prefix, f) {
                return match found {
                    _ if last => found,
                    Verdict { app: true, .. } => PART_OF_APP,
                    Verdict { trashed: true, .. } => IN_TRASH,
                    _ => found,
                };
            }
        }
        self.fallback(path)
    }

    fn in_use(&self, path: &Path) -> Option<Verdict> {
        self.own_exe
            .as_ref()
            .is_some_and(|exe| exe.starts_with(path))
            .then_some(v(Safety::Keep, "Acre itself is running from here."))
    }

    /// A rule that starts exactly at `path` and covers everything inside it.
    /// Only call it when no folder above has matched.
    pub fn rule_here(&self, path: &Path, facts: Facts) -> Option<Verdict> {
        use Safety::{Check, Keep, Safe};
        let path = normalise(path);
        if path == self.trash {
            return Some(TRASH);
        }
        let Ok(rel) = path.strip_prefix(&self.home) else {
            return system::rules::outside(&path, facts);
        };
        let parts: Vec<&str> = rel.iter().filter_map(|p| p.to_str()).collect();
        let (&name, above) = parts.split_last()?;
        let parent = path.parent()?;

        // Never clear anything in these, wherever they are.
        if name == ".git" {
            return Some(v(Keep, "Holds a project's full history."));
        }
        if let Some(found) = system::rules::inside_home(&parts, &path, facts, self.now) {
            return Some(found);
        }

        match parts.as_slice() {
            [".android", "avd"] => {
                return Some(elsewhere(
                    "Pretend Android phones for testing apps.",
                    "Delete them in Android Studio's Device Manager.",
                ));
            }
            [".ollama"] => {
                return Some(elsewhere(
                    "AI models you downloaded with Ollama.",
                    "In Terminal, type ollama list to see them, then ollama rm and a model's name.",
                ));
            }
            [".local", "share", "mise"] => {
                return Some(elsewhere(
                    "Programming tools installed with mise.",
                    "In Terminal, type mise prune. It removes versions none of your projects ask for.",
                ));
            }
            [".rustup"] => {
                return Some(elsewhere(
                    "Versions of the Rust programming language.",
                    "In Terminal, type rustup toolchain list, then rustup toolchain uninstall and a name.",
                ));
            }
            [".lmstudio", "models"] => {
                return Some(elsewhere(
                    "AI models you downloaded with LM Studio.",
                    "Delete the ones you don't use in LM Studio, under My Models.",
                ));
            }
            [".npm", "_cacache"]
            | [".bun", "install", "cache"]
            | [".cargo", "registry"]
            | [".gradle", "caches"] => {
                return Some(v(
                    Safe,
                    "Downloaded packages. They download again when needed.",
                ));
            }
            [".cache", x] => {
                return Some(if MODEL_CACHES.contains(x) {
                    v(
                        Check,
                        "Downloaded AI models. Getting them back can take a long time.",
                    )
                } else {
                    v(Safe, "Tool cache. It is rebuilt when needed.")
                });
            }
            _ => {}
        }

        // Project folders. Tools installed in hidden folders, with app data or inside
        // apps carry their own node_modules and would break without them.
        let in_tool = above.iter().any(|p| p.starts_with('.')) || system::rules::in_tool(above);
        if in_tool {
            return None;
        }
        if facts.is_dir {
            let beside = |f: &str| parent.join(f).is_file();
            if name == "node_modules" && beside("package.json") {
                return Some(v(
                    Safe,
                    "Project packages. Run the project's install command to get them back.",
                ));
            }
            if JS_BUILD.contains(&name) && beside("package.json") {
                return Some(v(Safe, "Build output. It is made again on the next build."));
            }
            if (name == "target" || name == "target.noindex") && beside("Cargo.toml") {
                // Acre's own build folder, while Acre runs from it.
                if self
                    .own_exe
                    .as_ref()
                    .is_some_and(|exe| exe.starts_with(&path))
                {
                    return Some(v(Keep, "Acre itself is running from here."));
                }
                return Some(v(Safe, "Rust build output. The next build will be slower."));
            }
            if name == "Pods" && beside("Podfile") {
                return Some(v(
                    Safe,
                    "CocoaPods packages. Run pod install to get them back.",
                ));
            }
            if matches!(name, "__pycache__" | ".pytest_cache") {
                return Some(v(Safe, "Python cache. Python rebuilds it."));
            }
            if path.join("pyvenv.cfg").is_file() && matches!(name, "venv" | ".venv" | "env") {
                return Some(v(
                    Check,
                    "A Python environment. You would need to install its packages again.",
                ));
            }
        }

        let age = self.now - facts.modified;
        let lower = name.to_ascii_lowercase();
        if !facts.is_dir && system::rules::is_installer(&lower, above) {
            return Some(v(
                Check,
                "An installer. Usually not needed once the app is installed.",
            ));
        }
        if parts.len() == 2 && parts[0] == "Downloads" && facts.modified > 0 && age > 180 * DAY {
            return Some(v(Check, "Downloaded and not changed for over 6 months."));
        }
        if !facts.is_dir && facts.size >= 500_000_000 && facts.modified > 0 && age > 365 * DAY {
            return Some(v(Check, "Large, and not changed for over a year."));
        }
        None
    }

    /// When no rule matched.
    fn fallback(&self, path: &Path) -> Verdict {
        let Ok(rel) = path.strip_prefix(&self.home) else {
            return system::rules::fallback_outside(path);
        };
        let parts: Vec<&str> = rel.iter().filter_map(|p| p.to_str()).collect();
        if let Some(found) = system::rules::fallback_home(&parts) {
            return found;
        }
        match parts.as_slice() {
            [] => v(Safety::Keep, "This is your home folder."),
            [first, ..] if first.starts_with('.') => v(
                Safety::Keep,
                "Hidden settings or tools. Removing them could break something.",
            ),
            _ => v(
                Safety::Yours,
                "Your own files. Only you know if you need them.",
            ),
        }
    }
}

/// Shared with each system's own tests.
#[cfg(test)]
pub mod testing {
    use super::*;

    pub const NOW: i64 = 1_800_000_000;

    pub fn dir() -> Facts {
        Facts {
            is_dir: true,
            size: 10,
            modified: NOW,
        }
    }
    pub fn file(size: u64, days_old: i64) -> Facts {
        Facts {
            is_dir: false,
            size,
            modified: NOW - days_old * DAY,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{NOW, dir};
    use super::*;
    use std::fs;

    fn pretend_home() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let home = normalise(&tmp.path().canonicalize().unwrap());
        (tmp, home)
    }

    #[test]
    fn node_modules_needs_a_project_beside_it() {
        let (_tmp, home) = pretend_home();
        for p in [
            "code/app/node_modules",
            "code/loose/node_modules",
            ".tool/node_modules",
        ] {
            fs::create_dir_all(home.join(p)).unwrap();
        }
        fs::write(home.join("code/app/package.json"), "{}").unwrap();
        fs::write(home.join(".tool/package.json"), "{}").unwrap();
        let r = Rules::new(home.clone(), None, NOW);
        assert_eq!(
            r.verdict(&home.join("code/app/node_modules/x"), dir())
                .safety,
            Safety::Safe
        );
        assert_eq!(
            r.verdict(&home.join("code/loose/node_modules"), dir())
                .safety,
            Safety::Yours
        );
        assert_eq!(
            r.verdict(&home.join(".tool/node_modules"), dir()).safety,
            Safety::Keep
        );
    }

    #[test]
    fn never_offers_the_folder_acre_runs_from() {
        let (_tmp, home) = pretend_home();
        fs::create_dir_all(home.join("acre/target/debug")).unwrap();
        fs::write(home.join("acre/Cargo.toml"), "").unwrap();
        let r = Rules::new(home.clone(), Some(home.join("acre/target/debug/acre")), NOW);
        for p in ["acre", "acre/target", "acre/target/debug"] {
            let found = r.verdict(&home.join(p), dir());
            assert_eq!(found.safety, Safety::Keep, "{p}");
            assert!(found.reason.starts_with("Acre itself"), "{p}");
        }
        let home_itself = r.verdict(&home, dir());
        assert_eq!(home_itself.reason, "This is your home folder.");
        assert_eq!(
            r.rule_here(&home.join("acre/target"), dir())
                .unwrap()
                .safety,
            Safety::Keep
        );
    }
}
