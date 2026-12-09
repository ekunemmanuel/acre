//! Watches what is running, and closes things when asked. What only one system can
//! answer comes from its `processes`.

use crate::judge::{self, Group, Part, Proc, World};
use crate::system::processes::{self, Reader};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tauri::{AppHandle, Manager, State};

const TICK: Duration = Duration::from_secs(4);
/// Ports, services and the like change slowly and cost more to read.
const SLOW_TICKS: u32 = 4;

#[derive(Default)]
pub struct Memory {
    latest: Mutex<Option<Snapshot>>,
}

#[derive(Serialize, Clone)]
pub struct Snapshot {
    total: u64,
    used: u64,
    swap: u64,
    /// How much memory has been promised to programs, and the most that can be.
    /// Only Windows has a limit on it.
    promised: Option<(u64, u64)>,
    /// "normal", "warning" or "critical".
    pressure: &'static str,
    watching_for: u64,
    groups: Vec<Group>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

struct Watcher {
    system: System,
    reader: Reader,
    started: Instant,
    last_front: HashMap<u32, Instant>,
    cpu: HashMap<(u32, u64), f32>,
    world: World,
    ticks: u32,
}

impl Watcher {
    fn new() -> Self {
        Self {
            system: System::new(),
            reader: Reader::new(),
            started: Instant::now(),
            last_front: HashMap::new(),
            cpu: HashMap::new(),
            world: World {
                own_pid: std::process::id(),
                ..World::default()
            },
            ticks: 0,
        }
    }

    fn read_procs(&mut self) -> Vec<Proc> {
        let once = UpdateKind::OnlyIfNotSet;
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_exe(once)
                .with_cmd(once)
                .with_cwd(once)
                .with_user(once),
        );
        let all = self.system.processes();
        let me = all
            .get(&sysinfo::Pid::from_u32(self.world.own_pid))
            .and_then(|p| p.user_id());
        let mut procs: Vec<Proc> = all
            .values()
            .map(|p| Proc {
                pid: p.pid().as_u32(),
                parent: p.parent().map_or(0, |x| x.as_u32()),
                responsible: p.pid().as_u32(),
                started: p.start_time(),
                name: p.name().to_string_lossy().into_owned(),
                exe: p.exe().map(|e| e.display().to_string()).unwrap_or_default(),
                args: p
                    .cmd()
                    .iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect(),
                cwd: p.cwd().map(|c| c.display().to_string()).unwrap_or_default(),
                mine: me.is_some() && p.user_id() == me,
                memory: p.memory(),
                cpu: p.cpu_usage(),
            })
            .collect();
        self.reader.complete(&mut procs);
        procs
    }

    fn tick(&mut self) -> Snapshot {
        let mut procs = self.read_procs();
        // Averages over roughly the last half minute, so one quiet moment isn't "idle".
        let mut smoothed = HashMap::with_capacity(procs.len());
        for p in &mut procs {
            let id = (p.pid, p.started);
            let before = self.cpu.get(&id).copied().unwrap_or(p.cpu);
            p.cpu = before * 0.85 + p.cpu * 0.15;
            smoothed.insert(id, p.cpu);
        }
        self.cpu = smoothed;
        self.world.procs = procs;

        let all = self.ticks.is_multiple_of(SLOW_TICKS);
        self.ticks = self.ticks.wrapping_add(1);
        let world = &mut self.world;
        let front = self.reader.look(world, all);
        self.note_use(front);

        self.system.refresh_memory();
        Snapshot {
            total: self.system.total_memory(),
            used: self.system.used_memory(),
            swap: self.system.used_swap(),
            promised: processes::promised(),
            pressure: processes::pressure(),
            watching_for: self.started.elapsed().as_secs(),
            groups: judge::groups(&self.world, now()),
        }
    }

    /// Remembers when each app was last in front.
    fn note_use(&mut self, front: Option<u32>) {
        let t = Instant::now();
        let World {
            apps,
            seen_in_use,
            unused_for,
            ..
        } = &mut self.world;
        let open = |pid: &u32| apps.iter().any(|a| a.pid == *pid);
        self.last_front.retain(|pid, _| open(pid));
        seen_in_use.retain(open);
        for app in apps.iter() {
            // Until Acre sees it used, all it knows is "not since I started watching".
            self.last_front.entry(app.pid).or_insert(t);
        }
        if let Some(front) = front {
            self.last_front.insert(front, t);
            seen_in_use.insert(front);
        }
        *unused_for = self
            .last_front
            .iter()
            .map(|(pid, at)| {
                let secs = t.duration_since(*at).as_secs();
                (*pid, if Some(*pid) == front { 0 } else { secs.max(1) })
            })
            .collect();
    }
}

/// Watches from launch, so "not used for" means something by the time it's needed.
pub fn start_watching(app: AppHandle) {
    std::thread::spawn(move || {
        let mut watcher = Watcher::new();
        loop {
            let snapshot = watcher.tick();
            *lock(&app.state::<Memory>().latest) = Some(snapshot);
            std::thread::sleep(TICK);
        }
    });
}

#[tauri::command]
pub fn memory_snapshot(state: State<'_, Memory>) -> Option<Snapshot> {
    lock(&state.latest).clone()
}

pub const GONE: &str = "It has already closed.";

#[tauri::command]
pub fn quit_app(state: State<'_, Memory>, key: String, force: bool) -> Result<(), String> {
    quit(lock(&state.latest).as_ref(), &key, force)
}

fn quit(latest: Option<&Snapshot>, key: &str, force: bool) -> Result<(), String> {
    let group = latest
        .and_then(|s| s.groups.iter().find(|g| g.key == key))
        .ok_or(GONE)?;
    let allowed = if force {
        group.can_force
    } else {
        group.can_quit
    };
    if !allowed {
        return Err(group.reason.clone());
    }
    let main = group.main.ok_or(GONE)?;
    let same = still_same(&group.parts);
    if !same.iter().any(|p| p.pid == main) {
        return Err(GONE.into());
    }
    processes::quit(main, &same, force)
}

#[tauri::command]
pub fn stop_process(
    state: State<'_, Memory>,
    pid: u32,
    started: u64,
    force: bool,
) -> Result<(), String> {
    stop(lock(&state.latest).as_ref(), pid, started, force)
}

fn stop(latest: Option<&Snapshot>, pid: u32, started: u64, force: bool) -> Result<(), String> {
    let part = latest
        .and_then(|s| {
            s.groups
                .iter()
                .flat_map(|g| &g.parts)
                .find(|p| p.pid == pid && p.started == started)
        })
        .ok_or(GONE)?;
    if !part.can_stop {
        return Err(part.reason.clone());
    }
    if still_same(std::slice::from_ref(part)).is_empty() {
        return Err(GONE.into());
    }
    processes::stop(part, force)
}

/// Whether any program inside this folder is running right now.
pub fn is_running_from(folder: &Path) -> bool {
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    system
        .processes()
        .values()
        .any(|p| p.exe().is_some_and(|exe| exe.starts_with(folder)))
}

/// Process numbers are used again, so a number alone could now be something else.
fn still_same(parts: &[Part]) -> Vec<&Part> {
    let mut system = System::new();
    let id = |p: &Part| sysinfo::Pid::from_u32(p.pid);
    let ids: Vec<_> = parts.iter().map(id).collect();
    system.refresh_processes(ProcessesToUpdate::Some(&ids), true);
    parts
        .iter()
        .filter(|p| {
            system
                .process(id(p))
                .is_some_and(|now| now.start_time() == p.started)
        })
        .collect()
}

#[cfg(test)]
pub mod testing {
    use super::*;

    pub fn quit_holding(pid: u32, force: bool) -> Result<(), String> {
        let snapshot = Watcher::new().tick();
        let holds = |g: &&Group| g.parts.iter().any(|p| p.pid == pid);
        let group = snapshot.groups.iter().find(holds);
        quit(Some(&snapshot), &group.ok_or("not found")?.key, force)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn sees_this_computer() {
        let mut watcher = Watcher::new();
        let snapshot = watcher.tick();
        assert!(snapshot.used > 0 && snapshot.used <= snapshot.total);
        assert!(snapshot.groups.iter().any(|g| g.key == judge::SYSTEM));
        let me = std::process::id();
        let own = snapshot
            .groups
            .iter()
            .flat_map(|g| &g.parts)
            .find(|p| p.pid == me)
            .unwrap();
        assert!(own.memory > 0 && !own.can_stop);
    }

    #[test]
    #[ignore = "only a helper for the tests that need something running"]
    fn nap() {
        std::thread::sleep(Duration::from_secs(20));
    }

    #[test]
    fn stops_a_real_process_but_not_itself() {
        // macOS kills copies of its own tools, so this runs the test program again.
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "memory::tests::nap"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let snapshot = Watcher::new().tick();
        let parts = || snapshot.groups.iter().flat_map(|g| &g.parts);

        let me = parts().find(|p| p.pid == std::process::id()).unwrap();
        assert!(stop(Some(&snapshot), me.pid, me.started, true).is_err());

        let nap = parts().find(|p| p.pid == child.id()).unwrap();
        // Right number, wrong start time: a different process by now.
        assert!(stop(Some(&snapshot), nap.pid, nap.started + 1, false).is_err());
        let other = Part {
            started: nap.started + 1,
            ..nap.clone()
        };
        assert!(still_same(&[other]).is_empty());
        assert!(child.try_wait().unwrap().is_none());
        stop(Some(&snapshot), nap.pid, nap.started, false).unwrap();
        // It would have ended well by itself, but only after 20 seconds.
        assert!(!child.wait().unwrap().success());
        assert!(stop(Some(&snapshot), nap.pid, nap.started, false).is_err());
    }

    /// cargo test real_memory -- --ignored --nocapture
    #[test]
    #[ignore = "prints what is running on this computer"]
    fn real_memory() {
        let mut watcher = Watcher::new();
        watcher.tick();
        std::thread::sleep(Duration::from_secs(1));
        let t = Instant::now();
        let s = watcher.tick();
        println!(
            "tick {:?}, used {} of {} MB, promised {:?}, {}",
            t.elapsed(),
            s.used >> 20,
            s.total >> 20,
            s.promised.map(|(a, b)| (a >> 20, b >> 20)),
            s.pressure
        );
        let shown: u64 = s.groups.iter().map(|g| g.memory).sum();
        println!("boxes add up to {} MB", shown >> 20);
        for g in &s.groups {
            println!(
                "{:>6} MB {:>3} {:<28} {:?} quit={} force={} {}",
                g.memory >> 20,
                g.parts.len(),
                g.name,
                g.status,
                g.can_quit,
                g.can_force,
                g.reason
            );
            for p in g.parts.iter().take(3) {
                println!(
                    "{:>14} MB {} ({:?}) {}",
                    p.memory >> 20,
                    p.label,
                    p.status,
                    p.detail
                );
            }
        }
    }
}
