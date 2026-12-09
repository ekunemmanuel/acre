//! Empties the Trash. The only thing in Acre that can't be undone, so it deletes
//! exactly what the person was shown and nothing that arrived afterwards.

use crate::scan::{self, Kind, Progress, Tree};
use crate::system::files::{self, normalise};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

pub struct Listed {
    path: PathBuf,
    /// Tells apart two things that had the same name at different times.
    identity: u64,
}

#[derive(Serialize)]
pub struct Contents {
    pub items: usize,
    pub size: u64,
    pub biggest: Vec<Big>,
}

#[derive(Serialize)]
pub struct Big {
    name: String,
    size: u64,
}

pub fn look(trash: &Path) -> std::io::Result<(Contents, Vec<Listed>, Tree)> {
    // A link here could point the deletion at any folder.
    if !trash.symlink_metadata()?.is_dir() {
        return Err(std::io::Error::other("the Trash isn't a normal folder"));
    }
    let trash = trash.canonicalize()?;
    let mut listed = vec![];
    for entry in fs::read_dir(&trash)? {
        let entry = entry?;
        if !files::is_trash_note(&entry.file_name()) {
            listed.push(Listed {
                identity: files::identity(&entry.path())?,
                path: entry.path(),
            });
        }
    }
    let mut tree = scan::scan(&trash, &Progress::default())?
        .ok_or_else(|| std::io::Error::other("stopped"))?;
    if listed.is_empty() {
        // Only the system's own notes are left, and the person would call that empty.
        let top = &mut tree.nodes[0];
        top.children.clear();
        (top.size, top.files) = (0, 0);
    }
    let contents = Contents {
        items: listed.len(),
        size: tree.nodes[0].size,
        biggest: tree.nodes[0]
            .children
            .iter()
            .map(|&c| &tree.nodes[c as usize])
            .filter(|n| n.kind != Kind::Small)
            .take(6)
            .map(|n| Big {
                name: files::name_before_trash(&trash.join(&*n.name))
                    .unwrap_or_else(|| n.name.to_string()),
                size: n.size,
            })
            .collect(),
    };
    Ok((contents, listed, tree))
}

/// Deletes for good. Returns how many items couldn't be deleted.
pub fn empty(trash: &Path, listed: &[Listed]) -> std::io::Result<usize> {
    if !trash.symlink_metadata()?.is_dir() {
        return Err(std::io::Error::other("the Trash isn't a normal folder"));
    }
    let trash = trash.canonicalize()?;
    let mut failed = 0;
    for item in listed {
        let Ok(identity) = files::identity(&item.path) else {
            continue; // Already gone, or put back.
        };
        if item.path.parent() != Some(&*trash) || identity != item.identity {
            continue;
        }
        if remove(&item.path).is_ok() {
            files::deleted_from_trash(&item.path);
        } else {
            failed += 1;
        }
    }
    Ok(failed)
}

/// Doesn't follow links, so nothing outside the Trash is touched.
fn remove(path: &Path) -> std::io::Result<()> {
    let is_dir = path.symlink_metadata()?.is_dir();
    let delete = || {
        if is_dir {
            fs::remove_dir_all(path)
        } else {
            // On Windows, a link to a folder is removed like a folder.
            fs::remove_file(path).or_else(|e| fs::remove_dir(path).map_err(|_| e))
        }
    };
    delete().or_else(|_| {
        files::unlock(path);
        delete()
    })
}

/// Deletes one thing inside the Trash for good. `path` must be exactly where it really is.
pub fn delete_one(trash: &Path, path: &Path) -> Result<(), String> {
    const REFUSED: &str = files::NOT_IN_TRASH;
    if !trash.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(REFUSED.into());
    }
    // Files can have two names, so both sides have to use the same one.
    let trash = normalise(&trash.canonicalize().map_err(|_| REFUSED)?);
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(REFUSED.into());
    };
    let parent = parent
        .canonicalize()
        .map_err(|_| "It isn't there any more.")?;
    let parent = normalise(&parent);
    if !parent.starts_with(&trash) {
        return Err(REFUSED.into());
    }
    let path = parent.join(name);
    remove(&path).map_err(|_| files::DELETE_REFUSED)?;
    if parent == trash {
        files::deleted_from_trash(&path);
    }
    Ok(())
}

/// Brings the map's Trash up to date. Returns whether anything changed.
pub fn update_map(map: &mut Tree, trash: &Tree) -> bool {
    let Some(id) = map.find(&trash.root) else {
        return false;
    };
    let (old, new) = (&map.nodes[id as usize], &trash.nodes[0]);
    if (old.size, old.files, old.children.len()) == (new.size, new.files, new.children.len()) {
        return false;
    }
    map.refresh(id, trash);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pretend home folder with a pretend Trash. These tests never see the real one.
    fn pretend() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let trash = tmp.path().join(".Trash");
        fs::create_dir_all(trash.join("old/deep")).unwrap();
        fs::write(trash.join("old/deep/movie"), vec![1u8; 3_000_000]).unwrap();
        fs::write(trash.join("note"), "x").unwrap();
        fs::write(trash.join(files::testing::TRASH_NOTE), "note").unwrap();
        fs::write(tmp.path().join("precious"), vec![1u8; 2_000_000]).unwrap();
        (tmp, trash)
    }

    #[test]
    fn deletes_what_was_shown_and_nothing_newer() {
        let (tmp, trash) = pretend();
        let (contents, listed, _) = look(&trash).unwrap();
        assert_eq!(contents.items, 2);
        assert!(contents.size >= 3_000_000);
        assert_eq!(contents.biggest[0].name, "old");

        // After the question: one item arrives, and one is swapped for a namesake.
        fs::write(trash.join("arrived later"), "keep").unwrap();
        fs::write(trash.join("swap"), "keep").unwrap();
        fs::rename(trash.join("swap"), trash.join("note")).unwrap();

        assert_eq!(empty(&trash, &listed).unwrap(), 0);
        assert!(!trash.join("old").exists());
        assert!(trash.join("arrived later").exists());
        assert!(trash.join("note").exists());
        assert!(trash.join(files::testing::TRASH_NOTE).exists());
        assert!(tmp.path().join("precious").exists());
    }

    #[test]
    fn links_in_the_trash_do_not_lead_out_of_it() {
        let (tmp, trash) = pretend();
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("file"), "keep").unwrap();
        files::testing::link_folder(&outside, &trash.join("link"));
        files::testing::link_folder(&outside, &trash.join("old/link"));
        let (_, listed, _) = look(&trash).unwrap();
        assert_eq!(empty(&trash, &listed).unwrap(), 0);
        assert!(!trash.join("link").exists() && !trash.join("old").exists());
        assert!(outside.join("file").exists());

        // The Trash itself being a link is refused.
        let fake = tmp.path().join("fake");
        files::testing::link_folder(&outside, &fake);
        assert!(look(&fake).is_err() && empty(&fake, &listed).is_err());
        assert!(outside.join("file").exists());
    }

    #[test]
    fn deletes_read_only_folders() {
        let (_tmp, trash) = pretend();
        for p in ["old/deep/movie", "old/deep", "old"] {
            let mut permissions = fs::metadata(trash.join(p)).unwrap().permissions();
            permissions.set_readonly(true);
            fs::set_permissions(trash.join(p), permissions).unwrap();
        }
        let (_, listed, _) = look(&trash).unwrap();
        assert_eq!(empty(&trash, &listed).unwrap(), 0);
        assert!(!trash.join("old").exists());
    }

    #[test]
    fn the_map_follows_the_trash() {
        let (tmp, trash) = pretend();
        let mut map = scan::scan(tmp.path(), &Progress::default())
            .unwrap()
            .unwrap();
        let before = map.nodes[0].size;
        assert!(!update_map(&mut map, &look(&trash).unwrap().2));

        fs::write(trash.join("arrived"), vec![1u8; 4_000_000]).unwrap();
        assert!(update_map(&mut map, &look(&trash).unwrap().2));
        assert!(map.nodes[0].size >= before + 4_000_000);
        let trash_path = trash.canonicalize().unwrap();
        let arrived = map.find(&trash_path.join("arrived")).unwrap();
        assert!(map.is_attached(arrived) && map.path(arrived).exists());

        empty(&trash, &look(&trash).unwrap().1).unwrap();
        let (contents, _, now) = look(&trash).unwrap();
        assert_eq!((contents.items, contents.size), (0, 0));
        assert!(update_map(&mut map, &now));
        // Finder's note is still there, but the map shows an empty Trash.
        let top = &map.nodes[map.find(&trash_path).unwrap() as usize];
        assert_eq!((top.size, top.files, top.children.len()), (0, 0, 0));
        assert!(!update_map(&mut map, &now));
        assert!(map.nodes[0].size <= before - 3_000_000);
        assert!(map.nodes[0].size >= 2_000_000);
    }

    #[test]
    fn deletes_one_thing_only_if_it_is_in_the_trash() {
        let (tmp, trash) = pretend();
        let precious = tmp.path().join("precious");
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("file"), "keep").unwrap();
        files::testing::link_folder(&outside, &trash.join("link"));
        for p in [
            precious.clone(),
            trash.clone(),
            trash.join("../precious"),
            trash.join("link/file"),
            trash.join("missing"),
        ] {
            assert!(delete_one(&trash, &p).is_err(), "{}", p.display());
        }
        assert!(precious.exists() && trash.exists() && outside.join("file").exists());

        delete_one(&trash, &trash.join("old/deep/movie")).unwrap();
        assert!(trash.join("old/deep").exists() && !trash.join("old/deep/movie").exists());
        delete_one(&trash, &trash.join("link")).unwrap();
        assert!(outside.join("file").exists());
        delete_one(&trash, &trash.join("old")).unwrap();
        assert!(!trash.join("old").exists() && trash.join("note").exists());
    }

    /// A map of the whole disk can use a longer name for each file.
    #[test]
    fn deletes_one_thing_by_its_other_name() {
        let (tmp, trash) = pretend();
        let long = files::testing::other_name;
        assert!(long(&trash).join("note").exists());
        assert!(delete_one(&trash, &long(&tmp.path().join("precious"))).is_err());
        assert!(delete_one(&trash, &long(&trash)).is_err());
        assert!(tmp.path().join("precious").exists() && trash.exists());

        delete_one(&trash, &long(&trash.join("old/deep/movie"))).unwrap();
        delete_one(&trash, &long(&trash.join("old"))).unwrap();
        assert!(!trash.join("old").exists() && trash.join("note").exists());
        // And the other way round.
        delete_one(&long(&trash), &trash.join("note")).unwrap();
        assert!(!trash.join("note").exists());
    }
}
