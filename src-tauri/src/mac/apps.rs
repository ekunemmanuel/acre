//! On a Mac an app is one item, and `rules` already says which can go to the Trash.
//! These answer the same questions as on Windows, where apps bring an uninstaller.

use crate::rules::Verdict;
use std::path::Path;

#[derive(Clone)]
pub struct App {
    pub name: String,
}

pub struct Installed;

impl Installed {
    pub fn read() -> Self {
        Self
    }

    pub fn around(&self, _path: &Path) -> Option<&App> {
        None
    }

    pub fn judge(&self, _path: &Path, before: Verdict) -> (Verdict, Option<String>) {
        (before, None)
    }
}

impl App {
    pub fn uninstall(&self) -> Result<(), String> {
        Err("Move it to the Trash.".into())
    }

    pub fn is_listed(&self) -> bool {
        false
    }
}
