//! Storage commands. The interface refers to items by scan and id, never by path,
//! so it can only act on something Acre has actually seen.

use crate::memory;
use crate::rules::{Facts, Rules, Safety, Verdict};
use crate::saved::Saved;
use crate::scan::{self, Kind, Node, Progress, Tree};
use crate::system::{
    apps::{self, Installed},
    files,
    files::normalise,
};
use crate::trash_can;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Default)]
pub struct Storage {
    done: Mutex<Option<Scan>>,
    /// The map to go back to after a look in the Trash. Lock `done` first.
    aside: Mutex<Option<Scan>>,
    running: Mutex<Option<Arc<Progress>>>,
    last_id: AtomicU32,
    /// The latest move to the Trash, for Undo.
    undo: Mutex<Vec<Moved>>,
    saving: Mutex<()>,
    /// What the person was last shown of the Trash, and which showing it was.
    shown: Mutex<(u32, Vec<trash_can::Listed>)>,
    /// The app whose own uninstaller was started last.
    uninstalling: Mutex<Option<Uninstalling>>,
}

struct Uninstalling {
    scan: u32,
    id: u32,
    path: PathBuf,
    app: apps::App,
}

struct Moved {
    scan: u32,
    id: u32,
    name: String,
    size: u64,
    from: PathBuf,
    in_trash: PathBuf,
}

struct Scan {
    id: u32,
    tree: Tree,
    locked: u64,
    /// Seconds since 1970.
    at: i64,
    /// Only a look in the Trash, so it shouldn't replace the map of everything else.
    trash_only: bool,
}

impl Scan {
    fn view(&self, can_go_back: bool) -> ScanView {
        ScanView {
            scan: self.id,
            files: self.tree.nodes[0].files,
            bytes: self.tree.nodes[0].size,
            locked: self.locked,
            at: self.at,
            root: files::root_text(&self.tree.root),
            trash_only: self.trash_only,
            can_go_back,
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

const STALE: &str = "This map is out of date. Scan again.";

#[derive(Deserialize)]
#[serde(rename_all = "lowercase", tag = "kind", content = "path")]
pub enum Target {
    Home,
    Disk,
    Trash,
    Folder(PathBuf),
}

#[derive(Serialize, Clone)]
struct ProgressView {
    files: u64,
    bytes: u64,
}

#[derive(Serialize)]
pub struct ScanView {
    scan: u32,
    files: u64,
    bytes: u64,
    locked: u64,
    at: i64,
    root: String,
    trash_only: bool,
    can_go_back: bool,
}

#[derive(Serialize)]
pub struct DiskView {
    total: u64,
    free: u64,
}

#[derive(Serialize)]
pub struct ItemView {
    id: u32,
    name: String,
    size: u64,
    files: u64,
    modified: i64,
    kind: Kind,
    #[serde(flatten)]
    verdict: Verdict,
    /// The app to uninstall from here with its own uninstaller.
    uninstall: Option<String>,
    children: Vec<ItemView>,
    /// Children too small to send, added together.
    rest_size: u64,
    rest_count: usize,
}

#[derive(Serialize)]
pub struct Crumb {
    id: u32,
    name: String,
}

#[derive(Serialize)]
pub struct FolderView {
    path: String,
    trail: Vec<Crumb>,
    item: ItemView,
}

#[derive(Serialize)]
pub struct Suggestion {
    id: u32,
    name: String,
    folder: String,
    size: u64,
    modified: i64,
    kind: Kind,
    #[serde(flatten)]
    verdict: Verdict,
}

#[derive(Serialize)]
pub struct Trashed {
    id: u32,
    name: String,
    size: u64,
    error: Option<String>,
}

#[tauri::command]
pub fn disk_info() -> Result<DiskView, String> {
    let (total, free) = files::disk_space().ok_or("Couldn't read the disk size.")?;
    Ok(DiskView { total, free })
}

#[tauri::command]
pub async fn start_scan(
    app: AppHandle,
    state: State<'_, Storage>,
    target: Target,
) -> Result<Option<ScanView>, String> {
    let trash_only = matches!(target, Target::Trash);
    let root = match target {
        Target::Home => files::home().ok_or(NO_HOME)?,
        Target::Disk => files::whole_disk().ok_or(NO_HOME)?,
        Target::Trash => trash_folder()?,
        Target::Folder(path) => path,
    };
    let progress = Arc::new(Progress::default());
    {
        let mut running = lock(&state.running);
        if running.is_some() {
            return Err("A scan is already running.".into());
        }
        *running = Some(progress.clone());
    }

    let reporter = {
        let (app, progress) = (app.clone(), Arc::downgrade(&progress));
        std::thread::spawn(move || {
            while let Some(p) = progress.upgrade() {
                let view = ProgressView {
                    files: p.files.load(Relaxed),
                    bytes: p.bytes.load(Relaxed),
                };
                drop(p);
                let _ = app.emit("scan-progress", view);
                std::thread::sleep(Duration::from_millis(150));
            }
        })
    };

    let work = progress.clone();
    let result = tauri::async_runtime::spawn_blocking(move || scan::scan(&root, &work)).await;
    *lock(&state.running) = None;
    let locked = progress.locked.load(Relaxed);
    drop(progress);
    drop(reporter);

    let tree = match result {
        Ok(Ok(Some(tree))) => tree,
        Ok(Ok(None)) => return Ok(None),
        Ok(Err(e)) => return Err(format!("Couldn't read that folder: {e}")),
        Err(e) => return Err(format!("The scan stopped unexpectedly: {e}")),
    };
    let scan = Scan {
        id: state.last_id.fetch_add(1, Relaxed) + 1,
        tree,
        locked,
        at: now(),
        trash_only,
    };
    let view = {
        let mut done = lock(&state.done);
        let mut aside = lock(&state.aside);
        let before = done.take().filter(|s| !s.trash_only);
        *aside = if trash_only {
            before.or_else(|| aside.take())
        } else {
            None
        };
        let view = scan.view(aside.is_some());
        *done = Some(scan);
        view
    };
    save_soon(&app);
    Ok(Some(view))
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn saved_file(app: &AppHandle) -> Option<PathBuf> {
    Some(app.path().app_local_data_dir().ok()?.join("last-scan"))
}

/// Saves the map in the background. A failure only means scanning again next time.
fn save_soon(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<Storage>();
        // One at a time, each with the newest map.
        let _turn = lock(&state.saving);
        let saved = {
            let (done, aside) = (lock(&state.done), lock(&state.aside));
            let Some(scan) = done.iter().chain(aside.iter()).find(|s| !s.trash_only) else {
                return;
            };
            Saved::new(scan.tree.compacted(), scan.locked, scan.at)
        };
        if let Some(Err(e)) = saved_file(&app).map(|file| saved.write(&file)) {
            log::warn!("Couldn't save the scan: {e}");
        }
    });
}

/// The map already open, or the one saved last time.
#[tauri::command]
pub async fn last_scan(app: AppHandle) -> Result<Option<ScanView>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Storage>();
        let mut done = lock(&state.done);
        if done.is_none() {
            *done = saved_file(&app)
                .and_then(|f| Saved::read(&f))
                .map(|s| Scan {
                    id: state.last_id.fetch_add(1, Relaxed) + 1,
                    tree: s.tree,
                    locked: s.locked,
                    at: s.at,
                    trash_only: false,
                });
        }
        let can_go_back = lock(&state.aside).is_some();
        done.as_ref().map(|s| s.view(can_go_back))
    })
    .await
    .map_err(|e| e.to_string())
}

/// Leaves the Trash for the map that was open before.
#[tauri::command]
pub async fn back_to_map(state: State<'_, Storage>) -> Result<Option<ScanView>, String> {
    let mut done = lock(&state.done);
    if let Some(scan) = lock(&state.aside).take() {
        *done = Some(scan);
    }
    Ok(done.as_ref().map(|s| s.view(false)))
}

#[tauri::command]
pub fn cancel_scan(state: State<'_, Storage>) {
    if let Some(p) = &*lock(&state.running) {
        p.cancel.store(true, Relaxed);
    }
}

fn facts(node: &Node) -> Facts {
    Facts {
        is_dir: matches!(node.kind, Kind::Folder | Kind::Locked),
        size: node.size,
        modified: node.modified,
    }
}

/// The name people know it by. `path` is where the item is.
fn label(rules: &Rules, node: &Node, path: &Path) -> String {
    match node.kind {
        Kind::Small if node.files == 1 => "1 small file".into(),
        Kind::Small => format!("{} small files", node.files),
        _ if rules.is_trash(path) => files::TRASH_NAME.into(),
        _ if path.parent().is_some_and(|p| rules.is_trash(p)) => {
            files::name_before_trash(path).unwrap_or_else(|| node.name.to_string())
        }
        _ if is_whole_disk(path) => "Whole disk".into(),
        _ => node.name.to_string(),
    }
}

fn is_whole_disk(path: &Path) -> bool {
    files::whole_disk().is_some_and(|disk| normalise(&disk) == normalise(path))
}

fn judge(rules: &Rules, node: &Node, path: &Path) -> Verdict {
    if node.kind != Kind::Small {
        return rules.verdict(path, facts(node));
    }
    // Stands for the loose files in `path`, so it's judged like a file in there.
    // It can't be moved as one item, whatever the colour.
    let mut verdict = rules.verdict(&path.join("file"), facts(node));
    if verdict.safety.can_trash() {
        verdict.reason = files::SMALL_FILES;
    }
    verdict
}

/// `depth` levels of children, skipping any too small to see.
fn item_view(
    tree: &Tree,
    rules: &Rules,
    installed: &Installed,
    id: u32,
    path: &Path,
    depth: u32,
    floor: u64,
) -> ItemView {
    const MOST: usize = 60;
    let node = &tree.nodes[id as usize];
    let mut children = vec![];
    let (mut rest_size, mut rest_count) = (0, 0);
    if depth > 0 {
        for (i, &child) in node.children.iter().enumerate() {
            let c = &tree.nodes[child as usize];
            if i >= MOST || c.size < floor || c.size == 0 {
                rest_size += c.size;
                rest_count += 1;
                continue;
            }
            let at = if c.kind == Kind::Small {
                path.to_path_buf()
            } else {
                path.join(&*c.name)
            };
            children.push(item_view(
                tree,
                rules,
                installed,
                child,
                &at,
                depth - 1,
                floor,
            ));
        }
    }
    let mut verdict = judge(rules, node, path);
    let mut uninstall = None;
    if node.kind == Kind::Folder {
        (verdict, uninstall) = installed.judge(path, verdict);
    }
    ItemView {
        id,
        name: label(rules, node, path),
        size: node.size,
        files: node.files,
        modified: node.modified,
        kind: node.kind,
        verdict,
        uninstall,
        children,
        rest_size,
        rest_count,
    }
}

fn rules() -> Result<Rules, String> {
    Rules::for_this_computer().ok_or_else(|| NO_HOME.into())
}

#[tauri::command]
pub async fn open_folder(
    state: State<'_, Storage>,
    scan: u32,
    id: u32,
) -> Result<FolderView, String> {
    let rules = rules()?;
    let done = lock(&state.done);
    let tree = &done.as_ref().filter(|s| s.id == scan).ok_or(STALE)?.tree;
    if !tree.is_attached(id) {
        return Err(STALE.into());
    }
    let path = tree.path(id);
    let floor = tree.nodes[id as usize].size / 4000;
    Ok(FolderView {
        path: normalise(&path).display().to_string(),
        trail: tree
            .trail(id)
            .into_iter()
            .map(|i| Crumb {
                id: i,
                name: label(&rules, &tree.nodes[i as usize], &tree.path(i)),
            })
            .collect(),
        item: item_view(tree, &rules, &Installed::read(), id, &path, 3, floor),
    })
}

/// The outermost clearable items, largest first.
fn find_suggestions(tree: &Tree, rules: &Rules) -> Vec<(u32, PathBuf, Verdict)> {
    const WORTH_IT: u64 = 1_000_000;
    const WORTH_ADVICE: u64 = 500_000_000;
    let mut found = vec![];
    let mut queue = vec![(0u32, tree.root.clone())];
    while let Some((id, path)) = queue.pop() {
        for &child in &tree.nodes[id as usize].children {
            let node = &tree.nodes[child as usize];
            // Largest first, so the rest are smaller still.
            if node.size < WORTH_IT {
                break;
            }
            if node.kind == Kind::Small {
                continue;
            }
            let at = path.join(&*node.name);
            match rules.rule_here(&at, facts(node)) {
                // Advice is only worth reading for something big.
                Some(v) if v.safety == Safety::Elsewhere && node.size < WORTH_ADVICE => {}
                Some(v) if v.safety == Safety::Keep => {}
                // Installed, and not clutter.
                Some(v) if v.app => {}
                Some(_) => {
                    // Scanning may have started inside a folder with its own rule.
                    let full = rules.verdict(&at, facts(node));
                    if matches!(
                        full.safety,
                        Safety::Safe | Safety::Check | Safety::Elsewhere
                    ) {
                        found.push((child, at, full));
                    }
                }
                None if node.kind == Kind::Folder => queue.push((child, at)),
                None => {}
            }
        }
    }
    found.sort_by_key(|(id, ..)| std::cmp::Reverse(tree.nodes[*id as usize].size));
    found.truncate(300);
    found
}

#[tauri::command]
pub async fn suggestions(state: State<'_, Storage>, scan: u32) -> Result<Vec<Suggestion>, String> {
    let rules = rules()?;
    let done = lock(&state.done);
    let tree = &done.as_ref().filter(|s| s.id == scan).ok_or(STALE)?.tree;
    Ok(find_suggestions(tree, &rules)
        .into_iter()
        .map(|(id, path, verdict)| {
            let node = &tree.nodes[id as usize];
            Suggestion {
                id,
                name: node.name.to_string(),
                folder: path
                    .parent()
                    .map(|p| normalise(p).display().to_string())
                    .unwrap_or_default(),
                size: node.size,
                modified: node.modified,
                kind: node.kind,
                verdict,
            }
        })
        .collect())
}

/// Where the item really is, if it's still what was scanned.
fn still_there(path: &Path, node: &Node) -> Result<PathBuf, String> {
    if node.kind == Kind::Small {
        return Err(files::SMALL_FILES.into());
    }
    if node.kind == Kind::Locked {
        return Err("Acre can't see inside this, so it won't move it.".into());
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err("Acre couldn't work out where this is.".into());
    };
    // If a folder above was swapped for a link, this is where the file really is.
    let real = parent
        .canonicalize()
        .map_err(|_| "It isn't there any more.")?
        .join(name);
    if normalise(&real) != normalise(path) {
        return Err("It has moved since the scan. Scan again.".into());
    }
    if !files::is_exact_name(name) {
        return Err("It has an unusual name that could be mistaken for another file's.".into());
    }
    let meta = real
        .symlink_metadata()
        .map_err(|_| "It isn't there any more.")?;
    if meta.is_symlink() || meta.is_dir() != facts(node).is_dir {
        return Err("It has changed since the scan. Scan again.".into());
    }
    Ok(real)
}

/// Last check before the Trash, against the disk as it is now and not as it was scanned.
fn check_before_trash(rules: &Rules, path: &Path, node: &Node) -> Result<PathBuf, String> {
    let real = still_there(path, node)?;
    let verdict = rules.verdict(&real, facts(node));
    if !verdict.safety.can_trash() {
        return Err(verdict.reason.into());
    }
    if verdict.app && memory::is_running_from(&normalise(&real)) {
        return Err("It's open. Quit it first, then try again.".into());
    }
    Ok(normalise(&real))
}

/// The system protects some apps with a password, which only its file manager can ask for.
fn is_app(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "app")
}

#[tauri::command]
pub async fn undo_trash(app: AppHandle) -> Result<Vec<Trashed>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Storage>();
        let batch = std::mem::take(&mut *lock(&state.undo));
        let mut done = lock(&state.done);
        let mut aside = lock(&state.aside);
        let results = batch
            .into_iter()
            .map(|m| {
                let outcome = files::put_back(&m.in_trash, &m.from);
                let map = done.iter_mut().chain(aside.iter_mut());
                if let (Ok(()), Some(scan)) = (&outcome, map.into_iter().find(|s| s.id == m.scan)) {
                    scan.tree.restore(m.id);
                }
                Trashed {
                    id: m.id,
                    name: m.name,
                    size: m.size,
                    error: outcome.err(),
                }
            })
            .collect();
        save_soon(&app);
        results
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn move_to_trash(
    app: AppHandle,
    scan: u32,
    ids: Vec<u32>,
) -> Result<Vec<Trashed>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Storage>();
        let rules = rules()?;
        let mut done = lock(&state.done);
        let tree = &mut done.as_mut().filter(|s| s.id == scan).ok_or(STALE)?.tree;
        let mut results = vec![];
        let mut undo = vec![];
        for id in ids {
            // Already gone along with a folder chosen earlier in the list.
            if id == 0 || !tree.is_attached(id) {
                continue;
            }
            let node = &tree.nodes[id as usize];
            let (name, size) = (label(&rules, node, &tree.path(id)), node.size);
            let outcome = check_before_trash(&rules, &tree.path(id), node).and_then(|from| {
                match files::to_trash(&from) {
                    Ok(in_trash) => Ok((from, in_trash)),
                    Err(_) if is_app(&from) => Err(files::APP_REFUSED.into()),
                    Err(e) => Err(e),
                }
            });
            let error = match outcome {
                Ok((from, in_trash)) => {
                    tree.remove(id);
                    undo.push(Moved {
                        scan,
                        id,
                        name: name.clone(),
                        size,
                        from,
                        in_trash,
                    });
                    None
                }
                Err(e) => Some(e),
            };
            results.push(Trashed {
                id,
                name,
                size,
                error,
            });
        }
        *lock(&state.undo) = undo;
        save_soon(&app);
        Ok(results)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Starts an app's own uninstaller, which takes it from there. Returns the app's name.
#[tauri::command]
pub async fn uninstall_app(app: AppHandle, scan: u32, id: u32) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Storage>();
        let path = {
            let done = lock(&state.done);
            let tree = &done.as_ref().filter(|s| s.id == scan).ok_or(STALE)?.tree;
            if id == 0 || !tree.is_attached(id) {
                return Err(STALE.into());
            }
            still_there(&tree.path(id), &tree.nodes[id as usize])?
        };
        // Looked up again, because it may have changed since it was shown.
        let found = Installed::read()
            .around(&path)
            .cloned()
            .ok_or("Acre can't find its uninstaller any more. Look for it in Settings.")?;
        found.uninstall()?;
        let name = found.name.clone();
        *lock(&state.uninstalling) = Some(Uninstalling {
            scan,
            id,
            path,
            app: found,
        });
        Ok(name)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Progressed {
    /// Still installed. Its uninstaller may be waiting for an answer, or was cancelled.
    Open,
    Gone,
    /// Uninstalled, with some files left in its folder so far.
    Left,
}

/// How far the uninstaller is. Also brings the map up to date.
#[tauri::command]
pub async fn uninstall_progress(app: AppHandle) -> Result<Progressed, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Storage>();
        let asked = lock(&state.uninstalling);
        let asked = asked.as_ref().ok_or("Nothing is being uninstalled.")?;
        let mut done = lock(&state.done);
        let tree = done.as_mut().filter(|s| s.id == asked.scan);
        let result = after_uninstall(tree.map(|s| &mut s.tree), asked.id, &asked.path, || {
            asked.app.is_listed()
        });
        if result != Progressed::Open {
            save_soon(&app);
        }
        Ok(result)
    })
    .await
    .map_err(|e| e.to_string())
    .flatten()
}

fn after_uninstall(
    map: Option<&mut Tree>,
    id: u32,
    path: &Path,
    is_listed: impl Fn() -> bool,
) -> Progressed {
    let map = map.filter(|tree| tree.is_attached(id));
    // Only "not found" counts, and not a folder that can't be read for a moment.
    let missing = path
        .symlink_metadata()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    if missing {
        if let Some(tree) = map {
            tree.remove(id);
        }
        return Progressed::Gone;
    }
    if is_listed() {
        return Progressed::Open;
    }
    if let (Some(tree), Ok(Some(newer))) = (map, scan::scan(path, &Progress::default())) {
        tree.refresh(id, &newer);
    }
    Progressed::Left
}

#[cfg(windows)]
#[tauri::command]
pub fn open_app_list() -> Result<(), String> {
    apps::open_list()
}

#[tauri::command]
pub fn show_in_finder(state: State<'_, Storage>, scan: u32, id: u32) -> Result<(), String> {
    let path = {
        let done = lock(&state.done);
        let tree = &done.as_ref().filter(|s| s.id == scan).ok_or(STALE)?.tree;
        tree.get(id).ok_or(STALE)?;
        tree.path(id)
    };
    files::show(&path)
}

const NO_HOME: &str = "No home folder found.";

fn trash_folder() -> Result<PathBuf, String> {
    Ok(files::trash_for(&files::home().ok_or(NO_HOME)?))
}

#[derive(Serialize)]
pub struct TrashView {
    showing: u32,
    /// The Trash on the current map, if it's on there.
    on_map: Option<u32>,
    map_changed: bool,
    #[serde(flatten)]
    contents: trash_can::Contents,
}

/// Also brings the map's Trash up to date.
/// `None` when the system won't let Acre look inside the Trash.
#[tauri::command]
pub async fn trash_info(app: AppHandle) -> Result<Option<TrashView>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Ok((contents, listed, trash)) = trash_can::look(&trash_folder()?) else {
            return Ok(None);
        };
        let state = app.state::<Storage>();
        let (on_map, map_changed) = match lock(&state.done).as_mut() {
            Some(scan) => {
                let changed = trash_can::update_map(&mut scan.tree, &trash);
                (scan.tree.find(&trash.root), changed)
            }
            None => (None, false),
        };
        if map_changed {
            save_soon(&app);
        }
        let mut shown = lock(&state.shown);
        shown.0 += 1;
        shown.1 = listed;
        Ok(Some(TrashView {
            showing: shown.0,
            on_map,
            map_changed,
            contents,
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Deletes for good what `trash_info` listed in that showing. Returns how many items are left over.
#[tauri::command]
pub async fn empty_trash(app: AppHandle, showing: u32) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Storage>();
        let listed = {
            let mut shown = lock(&state.shown);
            if shown.0 != showing {
                return Err(files::TRASH_CHANGED.into());
            }
            std::mem::take(&mut shown.1)
        };
        lock(&state.undo).clear();
        trash_can::empty(&trash_folder()?, &listed)
            .map_err(|e| format!("Couldn't empty the Trash: {e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Deletes one thing in the Trash for good.
#[tauri::command]
pub async fn delete_forever(app: AppHandle, scan: u32, id: u32) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Storage>();
        let mut done = lock(&state.done);
        let tree = &mut done.as_mut().filter(|s| s.id == scan).ok_or(STALE)?.tree;
        if id == 0 || !tree.is_attached(id) {
            return Err(STALE.into());
        }
        let path = still_there(&tree.path(id), &tree.nodes[id as usize])?;
        trash_can::delete_one(&trash_folder()?, &path)?;
        tree.remove(id);
        // Nothing left to put back.
        lock(&state.undo).retain(|m| m.in_trash.exists());
        save_soon(&app);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn open_trash() -> Result<(), String> {
    files::open_trash()
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub fn open_disk_access_settings() -> Result<(), String> {
    files::open_access_settings()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::files::testing::{CACHE, PROTECTED, SECRET, link_folder};
    use std::fs;
    use std::time::Instant;

    /// A pretend home folder with clutter, work and a secret.
    fn home() -> (tempfile::TempDir, Rules, Tree) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        for (path, bytes) in [
            (&*format!("{CACHE}/blob"), 5_000_000),
            (&*format!("{SECRET}/login"), 2_000_000),
            ("code/site/node_modules/pkg/lib", 3_000_000),
            ("code/site/package.json", 10),
            ("code/site/photo.png", 2_000_000),
        ] {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, vec![1u8; bytes]).unwrap();
        }
        let tree = scan::scan(&root, &Progress::default()).unwrap().unwrap();
        (tmp, Rules::new(normalise(&root), None, 1_800_000_000), tree)
    }
    fn id(tree: &Tree, end: &str) -> u32 {
        (0..tree.nodes.len() as u32)
            .find(|&i| tree.path(i).ends_with(end))
            .unwrap()
    }

    #[test]
    fn suggests_clutter_and_nothing_else() {
        let (_tmp, rules, tree) = home();
        let found: Vec<_> = find_suggestions(&tree, &rules)
            .iter()
            .map(|(_, p, _)| p.file_name().unwrap().to_str().unwrap().to_owned())
            .collect();
        let cache = CACHE.rsplit('/').next().unwrap();
        assert_eq!(found, [cache, "node_modules"]);
    }

    #[test]
    fn last_check_refuses_protected_moved_and_swapped_items() {
        let (tmp, rules, tree) = home();
        let root = tmp.path().canonicalize().unwrap();
        let check = |end: &str| {
            let i = id(&tree, end);
            check_before_trash(&rules, &tree.path(i), &tree.nodes[i as usize])
        };
        assert!(check(CACHE).is_ok());
        assert!(check(&format!("{SECRET}/login")).is_err());
        assert!(check(PROTECTED).is_err());

        // The cache is replaced by a link to the secrets.
        fs::rename(root.join(CACHE), root.join("moved")).unwrap();
        assert!(check(CACHE).is_err());
        link_folder(&root.join(SECRET), &root.join(CACHE));
        assert!(check(CACHE).is_err());
        assert!(check(&format!("{CACHE}/blob")).is_err());
    }

    #[test]
    fn the_map_follows_an_uninstaller() {
        let (tmp, _rules, mut tree) = home();
        let root = tmp.path().canonicalize().unwrap();
        let (site, i) = (root.join("code/site"), id(&tree, "code/site"));
        let before = tree.nodes[0].size;
        let mut check = |listed| after_uninstall(Some(&mut tree), i, &site, || listed);

        assert_eq!(check(true), Progressed::Open);
        fs::remove_dir_all(site.join("node_modules")).unwrap();
        assert_eq!(check(false), Progressed::Left);
        fs::remove_dir_all(&site).unwrap();
        assert_eq!(check(false), Progressed::Gone);
        assert!(!tree.is_attached(i));
        assert!(tree.nodes[0].size <= before - 5_000_000);
        assert_eq!(tree.nodes[0].files, 2);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn will_not_uninstall_an_app_that_is_open() {
        let (tmp, rules, _) = home();
        let root = tmp.path().canonicalize().unwrap();
        let inside = root.join("Applications/Nap.app/Contents/MacOS");
        fs::create_dir_all(&inside).unwrap();
        fs::copy(std::env::current_exe().unwrap(), inside.join("nap")).unwrap();
        let tree = scan::scan(&root, &Progress::default()).unwrap().unwrap();
        let i = id(&tree, "Nap.app");
        let check = || check_before_trash(&rules, &tree.path(i), &tree.nodes[i as usize]);

        let mut open = std::process::Command::new(inside.join("nap"))
            .args(["--ignored", "--exact", "memory::tests::nap"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let while_open = check();
        open.kill().unwrap();
        open.wait().unwrap();
        assert!(while_open.unwrap_err().contains("Quit it first"));
        assert!(check().is_ok());
    }

    /// cargo test real_uninstall -- --ignored
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "puts a made-up app in Applications and the real Trash, then cleans up"]
    fn real_uninstall() {
        let app = Path::new("/Applications/Acre Uninstall Test.app");
        fs::create_dir_all(app.join("Contents")).unwrap();
        fs::write(app.join("Contents/data"), vec![1u8; 2_000_000]).unwrap();
        let tree = scan::scan(
            Path::new("/System/Volumes/Data/Applications"),
            &Progress::default(),
        )
        .unwrap()
        .unwrap();
        let i = id(&tree, "Acre Uninstall Test.app");
        let node = &tree.nodes[i as usize];
        let path = check_before_trash(&super::rules().unwrap(), &tree.path(i), node).unwrap();
        assert_eq!(path, app);
        let in_trash = files::to_trash(&path).unwrap();
        assert!(!app.exists());
        files::put_back(&in_trash, &path).unwrap();
        assert!(app.join("Contents/data").exists());
        fs::remove_dir_all(app).unwrap();
    }

    /// Everything the buttons do, with a made-up file and the real Trash.
    /// cargo test real_trash -- --ignored
    #[test]
    #[ignore = "uses the real Trash, then cleans up"]
    fn real_trash() {
        let rules = super::rules().unwrap();
        let trash = trash_folder().unwrap();
        let folder = files::home().unwrap().join("acre trash test");
        fs::create_dir(&folder).unwrap();
        let name = "acre test file, safe to delete";
        let file = folder.join(name);
        fs::write(&file, vec![1u8; 2_000_000]).unwrap();
        let before = trash_can::look(&trash).map(|(contents, ..)| contents.items);

        let move_it = || {
            let tree = scan::scan(&folder, &Progress::default()).unwrap().unwrap();
            let path = check_before_trash(&rules, &tree.path(1), &tree.nodes[1]).unwrap();
            let in_trash = files::to_trash(&path).unwrap();
            assert!(!file.exists() && in_trash.exists());
            (path, in_trash)
        };
        let (path, in_trash) = move_it();

        // Undo must not replace a newer file of the same name.
        fs::write(&file, "new").unwrap();
        assert!(files::put_back(&in_trash, &path).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"new");
        fs::remove_file(&file).unwrap();
        files::put_back(&in_trash, &path).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().len(), 2_000_000);
        assert!(!in_trash.exists());

        // Moved again, found in the Trash under its own name, and deleted there alone.
        // macOS may not let tests look inside the Trash.
        let (_, in_trash) = move_it();
        if let Ok((contents, _, tree)) = trash_can::look(&trash) {
            assert_eq!(contents.items, before.unwrap() + 1);
            let id = tree.find(&in_trash).unwrap();
            let node = &tree.nodes[id as usize];
            assert_eq!(label(&rules, node, &tree.path(id)), name);
            assert!(rules.verdict(&tree.path(id), facts(node)).trashed);
            let real = still_there(&tree.path(id), node).unwrap();
            trash_can::delete_one(&trash, &real).unwrap();
            assert_eq!(trash_can::look(&trash).unwrap().0.items, contents.items - 1);
        } else {
            fs::remove_file(&in_trash).unwrap();
        }
        assert!(!in_trash.exists());
        fs::remove_dir_all(&folder).unwrap();
    }

    /// ACRE_SCAN=/some/folder cargo test real_scan -- --ignored --nocapture
    #[test]
    #[ignore = "reads a real folder"]
    fn real_scan() {
        let root = PathBuf::from(std::env::var_os("ACRE_SCAN").unwrap());
        let progress = Progress::default();
        let t = Instant::now();
        let tree = scan::scan(&root, &progress).unwrap().unwrap();
        println!(
            "{:?}: {} files, {} MB, {} boxes, {} locked",
            t.elapsed(),
            tree.nodes[0].files,
            tree.nodes[0].size / 1_000_000,
            tree.nodes.len(),
            progress.locked.load(Relaxed)
        );
        let t = Instant::now();
        let found = find_suggestions(&tree, &super::rules().unwrap());
        let total: u64 = found
            .iter()
            .map(|(id, ..)| tree.nodes[*id as usize].size)
            .sum();
        println!(
            "{:?}: {} suggestions, {} MB",
            t.elapsed(),
            found.len(),
            total / 1_000_000
        );
        for (id, path, v) in found.iter().take(12) {
            println!(
                "{:>6} MB {:?} {}",
                tree.nodes[*id as usize].size / 1_000_000,
                v.safety,
                path.display()
            );
        }
    }
}
