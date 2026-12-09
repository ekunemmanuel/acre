//! Walks a folder in parallel and keeps a compact tree of what uses the space.
//!
//! Files under `SMALL` are merged into one entry per folder, so a disk with
//! millions of files doesn't turn Acre into a memory hog itself.

use crate::system::files::{self, Reader};
use rayon::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

const SMALL: u64 = 1_000_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Folder,
    File,
    /// All the small files directly inside one folder.
    Small,
    /// The system wouldn't let Acre look inside.
    Locked,
}

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub locked: AtomicU64,
    pub cancel: AtomicBool,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Node {
    pub name: Box<str>,
    pub parent: u32,
    pub size: u64,
    pub files: u64,
    pub modified: i64,
    pub kind: Kind,
    /// Largest first.
    pub children: Vec<u32>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Tree {
    pub root: PathBuf,
    pub nodes: Vec<Node>,
}

struct Raw {
    name: Box<str>,
    size: u64,
    files: u64,
    modified: i64,
    kind: Kind,
    children: Vec<Raw>,
}

struct Walk<'a> {
    reader: Reader,
    progress: &'a Progress,
    /// Files with several names (hard links) count once.
    linked: Mutex<HashSet<u64>>,
}

impl Walk<'_> {
    fn folder(&self, path: &Path, name: Box<str>, own_modified: i64) -> Raw {
        let mut raw = Raw {
            name,
            size: 0,
            files: 0,
            modified: 0,
            kind: Kind::Folder,
            children: vec![],
        };
        if self.progress.cancel.load(Relaxed) {
            return raw;
        }
        let Ok(entries) = self.reader.read(path) else {
            self.progress.locked.fetch_add(1, Relaxed);
            raw.kind = Kind::Locked;
            raw.modified = own_modified;
            return raw;
        };

        let mut folders = vec![];
        let (mut small_size, mut small_files, mut small_modified) = (0, 0, 0);
        let (mut seen_files, mut seen_bytes) = (0, 0);
        let mut linked = None;
        for entry in entries {
            let name: Box<str> = entry.name.to_string_lossy().into();
            if entry.folder {
                folders.push((path.join(entry.name), name, entry.modified));
                continue;
            }
            if let Some(id) = entry.id
                && !linked
                    .get_or_insert_with(|| self.linked.lock().unwrap_or_else(|e| e.into_inner()))
                    .insert(id)
            {
                continue;
            }
            seen_files += 1;
            seen_bytes += entry.size;
            if entry.size < SMALL {
                small_size += entry.size;
                small_files += 1;
                small_modified = small_modified.max(entry.modified);
            } else {
                raw.children.push(Raw {
                    name,
                    size: entry.size,
                    files: 1,
                    modified: entry.modified,
                    kind: Kind::File,
                    children: vec![],
                });
            }
        }
        // The folders below need it too.
        drop(linked);
        self.progress.files.fetch_add(seen_files, Relaxed);
        self.progress.bytes.fetch_add(seen_bytes, Relaxed);

        if small_files > 0 {
            raw.children.push(Raw {
                name: "".into(),
                size: small_size,
                files: small_files,
                modified: small_modified,
                kind: Kind::Small,
                children: vec![],
            });
        }
        raw.children.par_extend(
            folders
                .into_par_iter()
                .map(|(path, name, modified)| self.folder(&path, name, modified)),
        );
        raw.children
            .sort_unstable_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
        raw.children.shrink_to_fit();
        raw.size = raw.children.iter().map(|c| c.size).sum();
        raw.files = raw.children.iter().map(|c| c.files).sum();
        raw.modified = raw
            .children
            .iter()
            .map(|c| c.modified)
            .max()
            .unwrap_or(own_modified);
        raw
    }
}

/// Returns `None` when cancelled.
pub fn scan(root: &Path, progress: &Progress) -> std::io::Result<Option<Tree>> {
    let root = root.canonicalize()?;
    let modified = fs::metadata(&root)?
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    fs::read_dir(&root)?;
    let walk = Walk {
        reader: Reader::new(&root)?,
        progress,
        linked: Mutex::default(),
    };
    let name = root.file_name().map_or_else(
        || files::normalise(&root).display().to_string().into(),
        |n| n.to_string_lossy().into(),
    );
    // Deeply nested folders need more stack than rayon's default.
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(8)
        .stack_size(16 * 1024 * 1024)
        .build()
        .map_err(std::io::Error::other)?;
    let raw = pool.install(|| walk.folder(&root, name, modified));
    if progress.cancel.load(Relaxed) {
        return Ok(None);
    }
    let mut nodes = vec![];
    flatten(raw, 0, &mut nodes);
    Ok(Some(Tree { root, nodes }))
}

fn flatten(raw: Raw, parent: u32, nodes: &mut Vec<Node>) -> u32 {
    let id = nodes.len() as u32;
    nodes.push(Node {
        name: raw.name,
        parent,
        size: raw.size,
        files: raw.files,
        modified: raw.modified,
        kind: raw.kind,
        children: Vec::with_capacity(raw.children.len()),
    });
    for child in raw.children {
        let child = flatten(child, id, nodes);
        nodes[id as usize].children.push(child);
    }
    id
}

impl Tree {
    pub fn get(&self, id: u32) -> Option<&Node> {
        self.nodes.get(id as usize)
    }

    /// From the root down to `id`, including both.
    pub fn trail(&self, id: u32) -> Vec<u32> {
        let mut trail = vec![id];
        let mut at = id;
        while at != 0 {
            at = self.nodes[at as usize].parent;
            trail.push(at);
        }
        trail.reverse();
        trail
    }

    pub fn path(&self, id: u32) -> PathBuf {
        let mut path = self.root.clone();
        for step in self.trail(id).into_iter().skip(1) {
            let node = &self.nodes[step as usize];
            if node.kind != Kind::Small {
                path.push(&*node.name);
            }
        }
        path
    }

    /// The item at a path, whichever of its names is used.
    pub fn find(&self, path: &Path) -> Option<u32> {
        let (root, path) = (files::normalise(&self.root), files::normalise(path));
        let mut at = 0;
        for part in path.strip_prefix(root).ok()? {
            at = *self.nodes[at as usize].children.iter().find(|&&c| {
                let node = &self.nodes[c as usize];
                node.kind != Kind::Small && Some(&*node.name) == part.to_str()
            })?;
        }
        Some(at)
    }

    /// Still reachable, meaning neither it nor a folder above it was removed.
    pub fn is_attached(&self, id: u32) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        self.trail(id)
            .windows(2)
            .all(|pair| self.nodes[pair[0] as usize].children.contains(&pair[1]))
    }

    /// Takes an item out of the tree and corrects the totals above it.
    pub fn remove(&mut self, id: u32) {
        if id == 0 || !self.is_attached(id) {
            return;
        }
        let parent = self.nodes[id as usize].parent;
        self.nodes[parent as usize].children.retain(|&c| c != id);
        self.change_above(id, u64::saturating_sub);
    }

    /// Puts back an item taken out by `remove`.
    pub fn restore(&mut self, id: u32) {
        if id == 0 || self.get(id).is_none() || self.is_attached(id) {
            return;
        }
        let parent = self.nodes[id as usize].parent;
        self.nodes[parent as usize].children.push(id);
        self.change_above(id, u64::saturating_add);
    }

    /// Swaps everything inside a folder for a newer scan of that folder.
    pub fn refresh(&mut self, id: u32, newer: &Tree) {
        for child in self.nodes[id as usize].children.clone() {
            self.remove(child);
        }
        self.nodes[id as usize].kind = newer.nodes[0].kind;
        self.nodes[id as usize].modified = newer.nodes[0].modified;
        for &child in &newer.nodes[0].children {
            let copy = self.copy_from(newer, child, id);
            self.restore(copy);
        }
    }

    /// Adds a copy of an item and its contents, not yet listed in its parent.
    fn copy_from(&mut self, other: &Tree, from: u32, parent: u32) -> u32 {
        let node = &other.nodes[from as usize];
        let id = self.nodes.len() as u32;
        self.nodes.push(Node {
            name: node.name.clone(),
            parent,
            size: node.size,
            files: node.files,
            modified: node.modified,
            kind: node.kind,
            children: Vec::with_capacity(node.children.len()),
        });
        for &child in &node.children {
            let copy = self.copy_from(other, child, id);
            self.nodes[id as usize].children.push(copy);
        }
        id
    }

    /// A copy without the items that were taken out. Ids change.
    pub fn compacted(&self) -> Tree {
        let mut copy = Tree {
            root: self.root.clone(),
            nodes: vec![],
        };
        copy.copy_from(self, 0, 0);
        copy
    }

    fn change_above(&mut self, id: u32, change: fn(u64, u64) -> u64) {
        let (size, files) = (self.nodes[id as usize].size, self.nodes[id as usize].files);
        let trail = self.trail(id);
        let above = &trail[..trail.len() - 1];
        for &up in above {
            let node = &mut self.nodes[up as usize];
            node.size = change(node.size, size);
            node.files = change(node.files, files);
        }
        // With new sizes, folders may belong elsewhere in their parent's list.
        for &up in above {
            let mut children = std::mem::take(&mut self.nodes[up as usize].children);
            children.sort_by_key(|&c| std::cmp::Reverse(self.nodes[c as usize].size));
            self.nodes[up as usize].children = children;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: PathBuf, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![7u8; bytes]).unwrap();
    }
    fn find(tree: &Tree, name: &str) -> u32 {
        tree.nodes.iter().position(|n| &*n.name == name).unwrap() as u32
    }
    fn run(root: &Path) -> Tree {
        scan(root, &Progress::default()).unwrap().unwrap()
    }

    #[test]
    fn adds_up_sorts_and_merges_small_files() {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path().join("big/movie"), 3_000_000);
        write(tmp.path().join("mid/song"), 1_500_000);
        write(tmp.path().join("mid/a.txt"), 10);
        write(tmp.path().join("mid/b.txt"), 10);
        let tree = run(tmp.path());
        let root = &tree.nodes[0];
        assert_eq!(root.files, 4);
        assert!(root.size >= 4_500_000);
        assert_eq!(&*tree.nodes[root.children[0] as usize].name, "big");
        let mid = &tree.nodes[find(&tree, "mid") as usize];
        let small = mid
            .children
            .iter()
            .map(|&c| &tree.nodes[c as usize])
            .find(|n| n.kind == Kind::Small);
        assert_eq!(small.unwrap().files, 2);
    }

    #[test]
    fn ignores_links_to_elsewhere_and_counts_hard_links_once() {
        let outside = tempfile::tempdir().unwrap();
        write(outside.path().join("huge"), 5_000_000);
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path().join("one"), 2_000_000);
        fs::hard_link(tmp.path().join("one"), tmp.path().join("two")).unwrap();
        files::testing::link_folder(outside.path(), &tmp.path().join("link"));
        let tree = run(tmp.path());
        assert!(tree.nodes[0].size < 3_000_000, "{}", tree.nodes[0].size);
    }

    #[test]
    fn removing_an_item_corrects_totals() {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path().join("a/x"), 4_000_000);
        write(tmp.path().join("a/y"), 1_000_000);
        write(tmp.path().join("b/z"), 2_000_000);
        let mut tree = run(tmp.path());
        let (before, x) = (tree.nodes[0].size, find(&tree, "x"));
        let x_size = tree.nodes[x as usize].size;
        assert!(tree.path(x).ends_with("a/x"));
        tree.remove(x);
        tree.remove(x);
        assert_eq!(tree.nodes[0].size, before - x_size);
        assert!(!tree.is_attached(x));
        assert_eq!(&*tree.nodes[tree.nodes[0].children[0] as usize].name, "b");
        tree.restore(x);
        tree.restore(x);
        assert!(tree.is_attached(x));
        assert_eq!(tree.nodes[0].size, before);
        assert_eq!(&*tree.nodes[tree.nodes[0].children[0] as usize].name, "a");
    }

    #[test]
    fn can_be_cancelled() {
        let tmp = tempfile::tempdir().unwrap();
        let progress = Progress::default();
        progress.cancel.store(true, Relaxed);
        assert!(scan(tmp.path(), &progress).unwrap().is_none());
    }
}
