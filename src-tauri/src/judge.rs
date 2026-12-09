//! Groups processes into apps and decides which look idle. No system calls here,
//! so every decision can be tested. What an app's files look like differs between
//! computers, and is asked from the system's `processes`.

use crate::system::processes::{self as system, Sorter};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    /// The process this one works for, when that isn't its parent.
    pub responsible: u32,
    pub started: u64,
    pub name: String,
    pub exe: String,
    pub args: Vec<String>,
    pub cwd: String,
    /// Runs as the person using Acre.
    pub mine: bool,
    pub memory: u64,
    /// Smoothed, in percent of one core.
    pub cpu: f32,
}

/// Something people would call a running app.
#[derive(Clone, Debug, Default)]
pub struct App {
    pub pid: u32,
    pub name: String,
    /// Has an icon somewhere on the screen.
    pub visible: bool,
    /// Something people open themselves, even if it came with the system.
    pub opened: bool,
    /// Can be asked to quit the normal way.
    pub can_ask: bool,
}

#[derive(Default)]
pub struct World {
    pub procs: Vec<Proc>,
    pub apps: Vec<App>,
    pub own_pid: u32,
    /// Seconds since each app (by main process) was last in front, as seen by Acre.
    pub unused_for: HashMap<u32, u64>,
    /// Apps Acre has actually seen in front. For the others, `unused_for` only
    /// says how long Acre has been watching.
    pub seen_in_use: HashSet<u32>,
    pub with_windows: HashSet<u32>,
    /// Playing audio or keeping the computer awake.
    pub keeping_awake: HashSet<u32>,
    pub ports: HashMap<u32, Vec<u16>>,
    /// Background services the system itself starts and restarts.
    pub services: HashSet<u32>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Idle,
    Active,
    Quiet,
    Protected,
}

#[derive(Serialize, Debug, Clone)]
pub struct Part {
    pub pid: u32,
    pub started: u64,
    pub label: String,
    pub memory: u64,
    pub cpu: f32,
    pub status: Status,
    pub reason: String,
    /// Folder, port and what started it, when known.
    pub detail: String,
    pub can_stop: bool,
}

#[derive(Serialize, Debug, Clone)]
pub struct Group {
    pub key: String,
    pub name: String,
    pub memory: u64,
    pub cpu: f32,
    pub status: Status,
    pub reason: String,
    pub can_quit: bool,
    /// Can be made to close, even when it can't be asked.
    pub can_force: bool,
    /// Process to ask when quitting.
    #[serde(skip)]
    pub main: Option<u32>,
    pub parts: Vec<Part>,
}

/// Processes that always go together under one name, and can never be stopped.
#[derive(Clone, Copy)]
pub struct Fixed {
    pub key: &'static str,
    pub name: &'static str,
    /// Why, for the whole group and for one part of it.
    pub whole: &'static str,
    pub part: &'static str,
}

pub const SYSTEM: &str = "system";
const BUSY_CPU: f32 = 3.0;
const CALM_CPU: f32 = 1.0;
const JUST_USED: u64 = 5 * 60;
const IDLE_NO_WINDOWS: u64 = 30 * 60;
const IDLE_WITH_WINDOWS: u64 = 2 * 60 * 60;
const LEFTOVER_AGE: u64 = 30 * 60;

pub const DEV_TOOLS: &[&str] = &[
    "node", "bun", "deno", "python", "python3", "Python", "ruby", "java", "php", "esbuild",
];

pub fn file_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

/// What a process does inside its app, in plain words.
/// Arguments can hold passwords, so only known flags and a script's file name are used.
pub fn part_label(p: &Proc, is_main: bool) -> String {
    let flag = |name: &str| {
        p.args
            .iter()
            .find_map(|a| a.strip_prefix(name).and_then(|r| r.strip_prefix('=')))
    };
    match flag("--type") {
        Some("renderer") if p.args.iter().any(|a| a == "--extension-process") => {
            return "Extension".into();
        }
        Some("renderer") => return "Page or window".into(),
        Some("gpu-process") => return "Graphics".into(),
        Some("utility") => {
            let kind = flag("--utility-sub-type").unwrap_or_default();
            return match kind {
                k if k.contains("Network") => "Network",
                k if k.contains("Audio") => "Audio",
                k if k.contains("Storage") => "Storage",
                k if k.contains("Video") => "Camera",
                k if k.contains("Speech") => "Speech recognition",
                _ => "Helper",
            }
            .into();
        }
        _ => {}
    }
    if let Some(label) = system::web_part(p) {
        return label.into();
    }
    if is_main {
        return "The app itself".into();
    }
    if DEV_TOOLS.contains(&p.name.as_str()) {
        let script = p.args.iter().skip(1).find(|a| {
            let file = file_name(a);
            !a.starts_with('-')
                && file.len() <= 40
                && [".js", ".mjs", ".cjs", ".ts", ".py", ".rb", ".jar"]
                    .iter()
                    .any(|e| file.ends_with(e))
                || a.replace('\\', "/").contains("/.bin/")
        });
        if let Some(script) = script {
            return format!("{} {}", p.name, file_name(script));
        }
    }
    p.name.clone()
}

fn app_name(key: &str) -> String {
    file_name(key).trim_end_matches(".app").to_owned()
}

fn duration(seconds: u64) -> String {
    let (n, unit) = match seconds {
        s if s >= 86_400 => (s / 86_400, "day"),
        s if s >= 3600 => (s / 3600, "hour"),
        s => ((s / 60).max(1), "minute"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

pub fn groups(world: &World, now: u64) -> Vec<Group> {
    let by_pid: HashMap<u32, &Proc> = world.procs.iter().map(|p| (p.pid, p)).collect();
    let app_by_pid: HashMap<u32, &App> = world.apps.iter().map(|a| (a.pid, a)).collect();

    // Stopping anything Acre was started from would stop Acre too.
    let mut above_acre = HashSet::new();
    let mut at = world.own_pid;
    while at > 1 && above_acre.insert(at) {
        at = by_pid.get(&at).map_or(0, |p| p.parent);
    }

    let sorter = Sorter::new(world);
    let key_of = |p: &Proc| -> String {
        if let Some(fixed) = system::fixed(p) {
            return fixed.key.into();
        }
        if let Some(key) = sorter.app_key(p) {
            return key;
        }
        if system::is_system_path(&p.exe) || p.exe.is_empty() || !p.mine {
            // Web pages inside apps run as system helpers on the app's behalf.
            return by_pid
                .get(&p.responsible)
                .filter(|r| r.pid != p.pid && system::web_part(p).is_some())
                .and_then(|r| sorter.app_key(r))
                .unwrap_or_else(|| SYSTEM.into());
        }
        format!("tool:{}", p.name)
    };

    let mut members: HashMap<String, Vec<&Proc>> = HashMap::new();
    for p in &world.procs {
        members.entry(key_of(p)).or_default().push(p);
    }

    let started_by = |p: &Proc| -> Option<String> {
        let mut at = p.parent;
        for _ in 0..32 {
            let up = by_pid.get(&at)?;
            if let Some(key) = sorter.app_key(up) {
                return Some(app_name(&key));
            }
            at = up.parent;
        }
        None
    };

    let mut groups: Vec<Group> = members
        .into_iter()
        .map(|(key, procs)| {
            let is_tool = key.starts_with("tool:");
            let fixed = if key == SYSTEM {
                Some(system::THE_SYSTEM)
            } else {
                procs.first().and_then(|p| system::fixed(p))
            };
            let app = procs
                .iter()
                .filter_map(|p| app_by_pid.get(&p.pid))
                .filter(|a| a.visible && fixed.is_none())
                .min_by_key(|a| {
                    let started = by_pid.get(&a.pid).map_or(u64::MAX, |p| p.started);
                    (!a.can_ask, started)
                });
            let name = match app {
                _ if fixed.is_some() => fixed.map_or("", |f| f.name).into(),
                Some(a) if !a.name.is_empty() => a.name.clone(),
                _ if is_tool => key["tool:".len()..].to_owned(),
                _ => app_name(&key),
            };
            let holds_acre = procs.iter().any(|p| above_acre.contains(&p.pid));
            let cpu: f32 = procs.iter().map(|p| p.cpu).sum();

            let mut parts: Vec<Part> = procs
                .iter()
                .map(|p| {
                    let (status, reason) = if let Some(fixed) = fixed {
                        (Status::Protected, fixed.part.to_owned())
                    } else {
                        judge_part(world, p, is_tool, above_acre.contains(&p.pid), now)
                    };
                    let mut detail = vec![];
                    if let Some(ports) = world.ports.get(&p.pid) {
                        let list: Vec<_> = ports.iter().map(u16::to_string).collect();
                        detail.push(format!("local server on port {}", list.join(", ")));
                    }
                    if is_tool {
                        if p.cwd.len() > 1 {
                            detail.push(format!("in {}", p.cwd));
                        }
                        if let Some(by) = started_by(p) {
                            detail.push(format!("started by {by}"));
                        }
                    }
                    Part {
                        pid: p.pid,
                        started: p.started,
                        label: part_label(p, app.is_some_and(|a| a.pid == p.pid)),
                        memory: p.memory,
                        cpu: p.cpu,
                        status,
                        reason,
                        detail: detail.join(", "),
                        can_stop: is_tool && p.mine && status != Status::Protected,
                    }
                })
                .collect();
            parts.sort_by(|a, b| b.memory.cmp(&a.memory).then(a.pid.cmp(&b.pid)));

            let (status, reason) = if let Some(fixed) = fixed {
                (Status::Protected, fixed.whole.to_owned())
            } else if holds_acre && !is_tool {
                let why = if procs.iter().any(|p| p.pid == world.own_pid) {
                    "This is Acre."
                } else {
                    "Acre was started from this app, so quitting it would close Acre."
                };
                (Status::Protected, why.to_owned())
            } else if is_tool {
                judge_tool(&parts)
            } else {
                judge_app(world, app.map(|a| a.pid), &procs, cpu)
            };
            let service = procs.iter().any(|p| world.services.contains(&p.pid));
            let closable = app.filter(|a| {
                by_pid[&a.pid].mine && status != Status::Protected && (a.can_ask || !service)
            });
            Group {
                memory: procs.iter().map(|p| p.memory).sum(),
                cpu,
                can_quit: closable.is_some_and(|a| a.can_ask),
                can_force: closable.is_some(),
                main: app.map(|a| a.pid),
                key,
                name,
                status,
                reason,
                parts,
            }
        })
        .collect();
    groups.sort_by(|a, b| b.memory.cmp(&a.memory).then_with(|| a.key.cmp(&b.key)));
    groups
}

fn judge_part(world: &World, p: &Proc, is_tool: bool, above: bool, now: u64) -> (Status, String) {
    if above {
        return (Status::Protected, "Acre depends on this.".into());
    }
    if !is_tool {
        return (
            Status::Quiet,
            "Part of the app. It can't be stopped safely by itself.".into(),
        );
    }
    if world.services.contains(&p.pid) {
        return (Status::Quiet, system::SERVICE.into());
    }
    if p.cpu >= BUSY_CPU {
        return (Status::Active, "Working right now.".into());
    }
    let age = now.saturating_sub(p.started);
    if p.parent <= 1
        && p.cpu < CALM_CPU
        && age >= LEFTOVER_AGE
        && DEV_TOOLS.contains(&p.name.as_str())
    {
        return (
            Status::Idle,
            format!(
                "What started it has closed, and it's been running for {}.",
                duration(age)
            ),
        );
    }
    (Status::Quiet, format!("Running for {}.", duration(age)))
}

fn judge_tool(parts: &[Part]) -> (Status, String) {
    let count = |s| parts.iter().filter(|p| p.status == s).count();
    let idle = count(Status::Idle);
    if count(Status::Protected) == parts.len() {
        return (Status::Protected, "Acre depends on this.".into());
    }
    if count(Status::Active) > 0 {
        return (Status::Active, "Working right now.".into());
    }
    if idle == parts.len() {
        return (Status::Idle, "What started it has closed.".into());
    }
    if idle > 0 {
        return (
            Status::Quiet,
            format!("{idle} of {} look left over. Look inside.", parts.len()),
        );
    }
    (
        Status::Quiet,
        "Command-line tools, usually started by another app.".into(),
    )
}

fn judge_app(world: &World, main: Option<u32>, procs: &[&Proc], cpu: f32) -> (Status, String) {
    let Some(main) = main else {
        if procs.iter().all(|p| !p.mine) {
            return (
                Status::Quiet,
                "Runs under another account, so Acre can't close it.".into(),
            );
        }
        return (
            Status::Quiet,
            "A background helper. Quit it from its own app.".into(),
        );
    };
    // An app can have several processes with windows, and using any of them counts.
    let last_use = procs
        .iter()
        .filter(|p| world.seen_in_use.contains(&p.pid))
        .filter_map(|p| world.unused_for.get(&p.pid))
        .min();
    let seen = last_use.is_some();
    let unused = last_use.or(world.unused_for.get(&main)).copied();
    if unused == Some(0) {
        return (Status::Active, "You're using it now.".into());
    }
    if procs.iter().any(|p| world.keeping_awake.contains(&p.pid)) {
        return (Status::Active, system::AWAKE.into());
    }
    if cpu >= BUSY_CPU {
        return (Status::Active, "Working in the background.".into());
    }
    let Some(unused) = unused else {
        return (
            Status::Quiet,
            "Acre hasn't watched it long enough to tell.".into(),
        );
    };
    let windows = procs.iter().any(|p| world.with_windows.contains(&p.pid));
    if let Some(advice) = system::NO_WINDOWS
        && !windows
        && !seen
    {
        return (Status::Quiet, format!("Runs in the background. {advice}"));
    }
    if unused < JUST_USED {
        return if seen {
            (Status::Active, "Used in the last few minutes.".into())
        } else {
            (
                Status::Quiet,
                "Acre hasn't watched it long enough to tell.".into(),
            )
        };
    }
    let limit = if windows {
        IDLE_WITH_WINDOWS
    } else {
        IDLE_NO_WINDOWS
    };
    if unused >= limit && cpu < CALM_CPU {
        let time = duration(unused);
        return (
            Status::Idle,
            match system::NO_WINDOWS {
                _ if windows => format!("Not used for at least {time}."),
                None => format!("Not used for at least {time} and has no windows open."),
                Some(advice) => {
                    format!("Not used for at least {time} and has no windows open. {advice}")
                }
            },
        );
    }
    (
        Status::Quiet,
        format!("Not used for at least {}.", duration(unused)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::processes::testing as at;

    const NOW: u64 = 1_000_000;

    fn proc(pid: u32, parent: u32, exe: &str) -> Proc {
        Proc {
            pid,
            parent,
            responsible: pid,
            started: NOW - 7200,
            name: file_name(exe).trim_end_matches(".exe").into(),
            exe: exe.into(),
            mine: true,
            memory: 100,
            ..Default::default()
        }
    }
    fn app(pid: u32, name: &str) -> App {
        App {
            pid,
            name: name.into(),
            visible: true,
            opened: true,
            can_ask: true,
        }
    }
    fn find<'a>(groups: &'a [Group], name: &str) -> &'a Group {
        groups
            .iter()
            .find(|g| g.name == name)
            .unwrap_or_else(|| panic!("no {name}: {groups:#?}"))
    }

    /// Chrome with a helper, Acre started from an editor's terminal, an app with a web page.
    fn world() -> World {
        let mut page = proc(31, 1, at::WEB_PAGE);
        page.responsible = 30;
        let mut root = proc(5, 1, at::SERVICE);
        root.mine = false;
        World {
            own_pid: 23,
            procs: vec![
                root,
                proc(10, 1, at::CHROME),
                proc(11, 10, at::CHROME_HELPER),
                proc(20, 1, at::EDITOR),
                proc(21, 20, at::SHELL),
                proc(22, 21, at::NODE),
                proc(23, 22, at::ACRE),
                proc(24, 20, at::NODE),
                proc(25, 1, at::NODE),
                proc(30, 1, at::WITH_PAGES),
                page,
                proc(40, 1, at::DESKTOP),
            ],
            apps: vec![
                app(10, "Chrome"),
                app(20, "Editor"),
                app(30, "Reader"),
                App {
                    opened: false,
                    ..app(40, "Desktop")
                },
            ],
            // As if each had a window, like most apps.
            seen_in_use: HashSet::from([10, 20, 30]),
            ..Default::default()
        }
    }

    #[test]
    fn puts_helpers_with_their_app() {
        let g = groups(&world(), NOW);
        assert_eq!(find(&g, "Chrome").parts.len(), 2);
        assert_eq!(find(&g, "Reader").parts.len(), 2);
        assert!(find(&g, "Chrome").can_quit && find(&g, "Reader").can_quit);
    }

    #[test]
    fn never_offers_to_stop_the_system_acre_or_what_acre_runs_in() {
        let g = groups(&world(), NOW);
        let name = system::THE_SYSTEM.name;
        assert!(find(&g, name).parts.iter().any(|p| p.pid == 40));
        for name in [name, "Editor", "acre"] {
            let group = find(&g, name);
            assert_eq!(group.status, Status::Protected, "{name}");
            assert!(
                !group.can_quit && group.parts.iter().all(|p| !p.can_stop),
                "{name}"
            );
        }
        let node = find(&g, "node");
        let can_stop = |pid| node.parts.iter().find(|p| p.pid == pid).unwrap().can_stop;
        assert!(!can_stop(22) && can_stop(24) && can_stop(25));
    }

    #[test]
    fn parts_of_apps_cannot_be_stopped_alone() {
        assert!(
            find(&groups(&world(), NOW), "Chrome")
                .parts
                .iter()
                .all(|p| !p.can_stop)
        );
    }

    #[test]
    fn app_looks_idle_only_when_every_sign_agrees() {
        let status = |change: &dyn Fn(&mut World)| {
            let mut w = world();
            w.seen_in_use.clear();
            w.with_windows.insert(10);
            w.unused_for.insert(10, 3 * 3600);
            change(&mut w);
            find(&groups(&w, NOW), "Chrome").status
        };
        assert_eq!(status(&|_| {}), Status::Idle);
        assert_eq!(
            status(&|w| {
                w.keeping_awake.insert(11);
            }),
            Status::Active
        );
        assert_eq!(status(&|w| w.procs[2].cpu = 20.0), Status::Active);
        assert_eq!(
            status(&|w| {
                w.unused_for.insert(10, 0);
            }),
            Status::Active
        );
        assert_eq!(status(&|w| w.unused_for.clear()), Status::Quiet);
        // Two minutes of watching proves nothing unless Acre saw it used.
        assert_eq!(
            status(&|w| {
                w.unused_for.insert(10, 120);
            }),
            Status::Quiet
        );
        let just_used = |w: &mut World| {
            w.unused_for.insert(10, 120);
            w.seen_in_use.insert(10);
        };
        assert_eq!(status(&just_used), Status::Active);
        // An hour is long enough without windows, but not with one open.
        let an_hour = |w: &mut World| {
            w.unused_for.insert(10, 3600);
        };
        assert_eq!(status(&an_hour), Status::Quiet);
        let without_windows = |w: &mut World| {
            w.unused_for.insert(10, 3600);
            w.with_windows.clear();
            w.seen_in_use.insert(10);
        };
        assert_eq!(status(&without_windows), Status::Idle);
    }

    #[test]
    fn spots_leftover_tools_but_not_services() {
        let mut w = world();
        let status = |w: &World, pid| {
            let g = groups(w, NOW);
            find(&g, "node")
                .parts
                .iter()
                .find(|p| p.pid == pid)
                .unwrap()
                .status
        };
        assert_eq!(status(&w, 25), Status::Idle);
        assert_eq!(status(&w, 24), Status::Quiet);
        w.services.insert(25);
        assert_eq!(status(&w, 25), Status::Quiet);
    }

    #[test]
    fn labels_never_repeat_private_arguments() {
        let mut p = proc(1, 1, at::NODE);
        p.args = ["node", "--token=abc", "/x/site/server.js", "secret"]
            .map(String::from)
            .to_vec();
        assert_eq!(part_label(&p, false), "node server.js");
        p.args = ["node", "hunter2"].map(String::from).to_vec();
        assert_eq!(part_label(&p, false), "node");
        p.args = ["x", "--type=renderer", "--extension-process"]
            .map(String::from)
            .to_vec();
        assert_eq!(part_label(&p, false), "Extension");
    }
}
