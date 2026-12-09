//! Keeps the last scan on this Mac, so the map is there when Acre opens.
//! It holds file names, so only the person's own account can read it. Windows sees to
//! that by itself for the folder it's in.

use crate::scan::{Node, Tree};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::Path;

/// Raise it when the saved shape changes. Older files are then ignored.
const VERSION: u8 = 1;

#[derive(Serialize, Deserialize)]
pub struct Saved {
    version: u8,
    /// Seconds since 1970.
    pub at: i64,
    pub locked: u64,
    pub tree: Tree,
}

impl Saved {
    pub fn new(tree: Tree, locked: u64, at: i64) -> Self {
        Self {
            version: VERSION,
            at,
            locked,
            tree,
        }
    }

    pub fn write(&self, file: &Path) -> std::io::Result<()> {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let bytes = postcard::to_stdvec(self).map_err(std::io::Error::other)?;
        // Written beside the old one and swapped in, so quitting halfway leaves a good file.
        let half = file.with_extension("new");
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&half)?.write_all(&bytes)?;
        fs::rename(half, file)
    }

    /// `None` if there isn't one or it can't be trusted.
    pub fn read(file: &Path) -> Option<Self> {
        let bytes = fs::read(file).ok()?;
        if bytes.first() != Some(&VERSION) {
            return None;
        }
        let saved: Self = postcard::from_bytes(&bytes).ok()?;
        is_sound(&saved.tree.nodes).then_some(saved)
    }
}

/// A damaged file could otherwise send Acre round in circles.
fn is_sound(nodes: &[Node]) -> bool {
    let mut seen = vec![false; nodes.len()];
    !nodes.is_empty()
        && nodes.iter().enumerate().all(|(id, node)| {
            node.children.iter().all(|&c| {
                let c = c as usize;
                c > id
                    && c < nodes.len()
                    && nodes[c].parent as usize == id
                    && !std::mem::replace(&mut seen[c], true)
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Progress, scan};

    fn example() -> (tempfile::TempDir, Saved) {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("a")).unwrap();
        fs::write(tmp.path().join("a/film"), vec![1u8; 2_000_000]).unwrap();
        fs::write(tmp.path().join("gone"), vec![1u8; 3_000_000]).unwrap();
        let tree = scan(tmp.path(), &Progress::default()).unwrap().unwrap();
        (tmp, Saved::new(tree, 4, 99))
    }

    #[test]
    fn comes_back_the_same_without_removed_items() {
        let (tmp, mut saved) = example();
        let gone = saved.tree.find(&saved.tree.root.join("gone")).unwrap();
        saved.tree.remove(gone);
        saved.tree = saved.tree.compacted();
        let file = tmp.path().join("new folder/last");
        saved.write(&file).unwrap();
        saved.write(&file).unwrap();
        let back = Saved::read(&file).unwrap();
        assert_eq!((back.at, back.locked), (99, 4));
        assert_eq!(back.tree.root, saved.tree.root);
        assert_eq!(back.tree.nodes[0].size, saved.tree.nodes[0].size);
        let film = back.tree.find(&back.tree.root.join("a/film")).unwrap();
        assert!(back.tree.path(film).ends_with("a/film"));
        assert!(back.tree.nodes.iter().all(|n| &*n.name != "gone"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn ignores_missing_damaged_and_older_files() {
        let (tmp, mut saved) = example();
        let file = tmp.path().join("last");
        assert!(Saved::read(&file).is_none());
        saved.write(&file).unwrap();
        let good = fs::read(&file).unwrap();
        fs::write(&file, &good[..good.len() / 2]).unwrap();
        assert!(Saved::read(&file).is_none());
        let mut older = good.clone();
        older[0] = VERSION + 1;
        fs::write(&file, older).unwrap();
        assert!(Saved::read(&file).is_none());
        // A folder that contains itself.
        saved.tree.nodes[0].children.push(0);
        saved.write(&file).unwrap();
        assert!(Saved::read(&file).is_none());
    }
}
