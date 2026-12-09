//! Reads processes and app activity from macOS, and quits things when asked.

use crate::judge::{App, Fixed, Part, Proc, SYSTEM, World};
use core_foundation::base::{CFType, TCFType};
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_graphics::window as cgw;
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};
use std::collections::{HashMap, HashSet};
use std::process::Command;

pub const THE_SYSTEM: Fixed = Fixed {
    key: SYSTEM,
    name: "macOS",
    whole: "The system itself. macOS looks after this memory.",
    part: "Part of macOS.",
};
pub const SERVICE: &str = "A background service. macOS would start it again.";
pub const AWAKE: &str = "Playing sound or keeping your Mac awake.";
/// An app without windows can still be quit here.
pub const NO_WINDOWS: Option<&str> = None;

/// Parts of the desktop that look like apps.
const DESKTOP: &[&str] = &[
    "com.apple.finder",
    "com.apple.dock",
    "com.apple.loginwindow",
    "com.apple.systemuiserver",
    "com.apple.controlcenter",
    "com.apple.notificationcenterui",
    "com.apple.Spotlight",
    "com.apple.WindowManager",
];

/// `/Applications/Chrome.app/…/Helper.app/…` gives the outermost `.app`.
fn bundle(exe: &str) -> Option<&str> {
    exe.find(".app/").map(|i| &exe[..i + 4])
}

pub fn is_system_path(exe: &str) -> bool {
    [
        "/System/",
        "/usr/libexec/",
        "/usr/sbin/",
        "/usr/bin/",
        "/sbin/",
        "/bin/",
        "/Library/Apple/",
    ]
    .iter()
    .any(|p| exe.starts_with(p))
}

/// Nothing on a Mac needs a name of its own besides macOS.
pub fn fixed(_: &Proc) -> Option<Fixed> {
    None
}

/// What a web helper that macOS runs for other apps does.
pub fn web_part(p: &Proc) -> Option<&'static str> {
    let rest = p.name.split_once("WebKit")?.1;
    Some(match rest {
        r if r.starts_with(".GPU") => "Graphics",
        r if r.starts_with(".Networking") => "Network",
        r if r.starts_with(".WebContent") => "Page or window",
        _ => "Helper",
    })
}

/// Decides which app a process belongs to.
pub struct Sorter<'a> {
    apps: HashMap<u32, &'a App>,
}

impl<'a> Sorter<'a> {
    pub fn new(world: &'a World) -> Self {
        Self {
            apps: world.apps.iter().map(|a| (a.pid, a)).collect(),
        }
    }

    pub fn app_key(&self, p: &Proc) -> Option<String> {
        let b = bundle(&p.exe)?;
        let shown = self.apps.get(&p.pid).is_some_and(|a| a.opened);
        (shown || !is_system_path(&p.exe)).then(|| b.to_owned())
    }
}

/// The number Activity Monitor shows. Only allowed for the user's own processes.
fn footprint(pid: u32) -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    // SAFETY: the buffer matches the requested version of the structure.
    unsafe {
        let ok = libc::proc_pid_rusage(
            pid as i32,
            libc::RUSAGE_INFO_V2,
            info.as_mut_ptr().cast::<libc::rusage_info_t>(),
        );
        (ok == 0).then(|| info.assume_init().ri_phys_footprint)
    }
}

type ResponsibleFn = unsafe extern "C" fn(i32) -> i32;

/// Activity Monitor uses this to group helpers. It's undocumented, so Acre
/// carries on without it if a future macOS removes it.
fn responsible_lookup() -> Option<ResponsibleFn> {
    // SAFETY: the symbol, when present, has had this signature since macOS 10.14.
    unsafe {
        let symbol = libc::dlsym(
            libc::RTLD_DEFAULT,
            c"responsibility_get_pid_responsible_for_pid".as_ptr(),
        );
        (!symbol.is_null()).then(|| std::mem::transmute::<*mut libc::c_void, ResponsibleFn>(symbol))
    }
}

/// macOS makes more room on the disk as it's needed, so there's no fixed limit.
pub fn promised() -> Option<(u64, u64)> {
    None
}

/// "normal", "warning" or "critical", as macOS itself sees it.
pub fn pressure() -> &'static str {
    let mut level: i32 = 0;
    let mut size = std::mem::size_of::<i32>();
    // SAFETY: the value is a 4-byte integer and `size` says so.
    unsafe {
        libc::sysctlbyname(
            c"kern.memorystatus_vm_pressure_level".as_ptr(),
            (&raw mut level).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        );
    }
    match level {
        4 => "critical",
        2 => "warning",
        _ => "normal",
    }
}

fn running_apps() -> (Vec<App>, Option<u32>) {
    let workspace = NSWorkspace::sharedWorkspace();
    let apps = workspace
        .runningApplications()
        .iter()
        .map(|a| {
            let id = a.bundleIdentifier().map(|s| s.to_string());
            let policy = a.activationPolicy();
            App {
                pid: a.processIdentifier().max(0) as u32,
                name: a.localizedName().map(|s| s.to_string()).unwrap_or_default(),
                visible: policy != NSApplicationActivationPolicy::Prohibited,
                // Apple's own background helpers are packaged as apps too, without a Dock icon.
                opened: policy == NSApplicationActivationPolicy::Regular
                    && !DESKTOP.contains(&id.unwrap_or_default().as_str()),
                can_ask: true,
            }
        })
        .collect();
    let front = workspace
        .frontmostApplication()
        .map(|a| a.processIdentifier().max(0) as u32);
    (apps, front)
}

/// Owners of ordinary windows, including minimised ones. Reads no titles or contents.
fn window_owners() -> HashSet<u32> {
    let mut owners = HashSet::new();
    let Some(list) = cgw::copy_window_info(
        cgw::kCGWindowListOptionAll | cgw::kCGWindowListExcludeDesktopElements,
        cgw::kCGNullWindowID,
    ) else {
        return owners;
    };
    // SAFETY: these are constant strings owned by the system.
    let (layer_key, pid_key, bounds_key) = unsafe {
        (
            CFString::wrap_under_get_rule(cgw::kCGWindowLayer),
            CFString::wrap_under_get_rule(cgw::kCGWindowOwnerPID),
            CFString::wrap_under_get_rule(cgw::kCGWindowBounds),
        )
    };
    let number = |d: &CFDictionary<CFString, CFType>, key: &CFString| {
        d.find(key)
            .and_then(|v| v.downcast::<CFNumber>())
            .and_then(|n| n.to_f64())
    };
    for entry in list.iter() {
        // SAFETY: macOS documents each entry as a dictionary with string keys.
        let window: CFDictionary<CFString, CFType> =
            unsafe { CFDictionary::wrap_under_get_rule((*entry).cast()) };
        let large = window.find(&bounds_key).is_some_and(|b| {
            // SAFETY: the bounds value is a dictionary with string keys and number values.
            let b: CFDictionary<CFString, CFType> =
                unsafe { CFDictionary::wrap_under_get_rule(b.as_CFTypeRef().cast()) };
            let side = |name: &'static str| number(&b, &CFString::from_static_string(name));
            side("Width").unwrap_or(0.0) >= 100.0 && side("Height").unwrap_or(0.0) >= 100.0
        });
        if large
            && number(&window, &layer_key) == Some(0.0)
            && let Some(pid) = number(&window, &pid_key)
        {
            owners.insert(pid as u32);
        }
    }
    owners
}

fn output(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// From `pmset -g assertions`. Sound is held by coreaudiod "for PID" of the real app.
fn parse_awake(text: &str) -> HashSet<u32> {
    let digits = |s: &str| -> Option<u32> {
        s.chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .ok()
    };
    let mut pids = HashSet::new();
    for line in text.lines() {
        let line = line.trim_start();
        if let Some(rest) = line.strip_prefix("pid ") {
            let kind_matters = [
                "PreventUserIdle",
                "PreventSystemSleep",
                "NoDisplaySleep",
                "NoIdleSleep",
            ]
            .iter()
            .any(|k| rest.contains(k));
            if kind_matters {
                pids.extend(digits(rest));
            }
        } else if let Some((_, rest)) = line.split_once("Created for PID: ") {
            pids.extend(digits(rest));
        }
    }
    pids
}

/// From `lsof -F pn`: a `p<pid>` line, then `n<address>:<port>` lines.
fn parse_ports(text: &str) -> HashMap<u32, Vec<u16>> {
    let mut ports: HashMap<u32, Vec<u16>> = HashMap::new();
    let mut pid = 0;
    for line in text.lines() {
        if let Some(p) = line.strip_prefix('p') {
            pid = p.parse().unwrap_or(0);
        } else if let Some(port) = line
            .strip_prefix('n')
            .and_then(|n| n.rsplit(':').next())
            .and_then(|p| p.parse().ok())
        {
            let list = ports.entry(pid).or_default();
            if !list.contains(&port) {
                list.push(port);
            }
        }
    }
    ports
}

/// From `launchctl list`: pid, status, label.
fn parse_services(text: &str) -> HashSet<u32> {
    text.lines()
        // Apps opened normally are listed too, but macOS doesn't restart those.
        .filter(|l| !l.contains("\tapplication."))
        .filter_map(|l| l.split('\t').next()?.parse().ok())
        .collect()
}

/// Fills in what the shared watcher can't read by itself.
pub struct Reader {
    responsible: Option<ResponsibleFn>,
}

impl Reader {
    pub fn new() -> Self {
        Self {
            responsible: responsible_lookup(),
        }
    }

    pub fn complete(&mut self, procs: &mut [Proc]) {
        for p in procs {
            if let Some(f) = self.responsible {
                // SAFETY: takes any process number and returns -1 if it's gone.
                p.responsible = unsafe { f(p.pid as i32) }.max(0) as u32;
            }
            if let Some(memory) = footprint(p.pid) {
                p.memory = memory;
            }
        }
    }

    /// Updates what's open, and returns the app in front.
    /// `all` includes what changes slowly and costs more to read.
    pub fn look(&mut self, world: &mut World, all: bool) -> Option<u32> {
        if all {
            world.keeping_awake = parse_awake(&output("/usr/bin/pmset", &["-g", "assertions"]));
            world.ports = parse_ports(&output(
                "/usr/sbin/lsof",
                &["-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pn"],
            ));
            world.services = parse_services(&output("/bin/launchctl", &["list"]));
        }
        objc2::rc::autoreleasepool(|_| {
            if all {
                world.with_windows = window_owners();
            }
            let (apps, front) = running_apps();
            world.apps = apps;
            front
        })
    }
}

/// Asks the app to quit, or makes it. `main` was checked just before.
pub fn quit(main: u32, _parts: &[&Part], force: bool) -> Result<(), String> {
    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(main as i32)
        .ok_or(crate::memory::GONE)?;
    let sent = if force {
        app.forceTerminate()
    } else {
        app.terminate()
    };
    if sent {
        Ok(())
    } else {
        Err("macOS couldn't ask the app to quit.".into())
    }
}

/// `part` was checked just before.
pub fn stop(part: &Part, force: bool) -> Result<(), String> {
    let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
    // SAFETY: sending a signal has no memory effects here.
    if unsafe { libc::kill(part.pid as i32, signal) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

/// What the shared tests need to know about this system.
#[cfg(test)]
pub mod testing {
    pub const SERVICE: &str = "/usr/libexec/logd";
    pub const CHROME: &str = "/Applications/Chrome.app/Contents/MacOS/Chrome";
    pub const CHROME_HELPER: &str =
        "/Applications/Chrome.app/Contents/Helper.app/Contents/MacOS/Helper";
    pub const EDITOR: &str = "/Applications/Editor.app/Contents/MacOS/Editor";
    pub const SHELL: &str = "/bin/zsh";
    pub const NODE: &str = "/opt/bin/node";
    pub const ACRE: &str = "/Users/me/acre/target/debug/acre";
    pub const WITH_PAGES: &str = "/System/Applications/Reader.app/Contents/MacOS/Reader";
    pub const WEB_PAGE: &str = "/System/Library/XPC/com.apple.WebKit.WebContent";
    pub const DESKTOP: &str = "/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder";
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judge::{Status, groups};

    #[test]
    fn reads_what_keeps_the_mac_awake() {
        let text = "Listed by owning process:\n\
            \x20  pid 300(coreaudiod): [0x1] 00:01:00 PreventUserIdleSystemSleep named: \"audio\"\n\
            \tCreated for PID: 446.\n\
            \x20  pid 90(powerd): [0x2] 00:01:00 UserIsActive named: \"x\"\n";
        assert_eq!(parse_awake(text), HashSet::from([300, 446]));
    }

    #[test]
    fn reads_ports_and_services() {
        let ports = parse_ports("p12\nf3\nn127.0.0.1:5173\nn[::1]:5173\np13\nn*:80\n");
        assert_eq!(ports, HashMap::from([(12, vec![5173]), (13, vec![80])]));
        let list = "PID\tStatus\tLabel\n55\t0\tcom.example.agent\n-\t0\tcom.off\n60\t0\tapplication.com.x.1\n";
        assert_eq!(parse_services(list), HashSet::from([55]));
    }

    #[test]
    fn apple_helpers_without_a_dock_icon_belong_to_macos() {
        let exe = "/System/Library/CoreServices/Agent.app/Contents/MacOS/Agent";
        let world = World {
            procs: vec![Proc {
                pid: 50,
                exe: exe.into(),
                mine: true,
                ..Proc::default()
            }],
            apps: vec![App {
                pid: 50,
                name: "Agent".into(),
                visible: true,
                can_ask: true,
                ..App::default()
            }],
            ..World::default()
        };
        let all = groups(&world, 0);
        assert_eq!((all.len(), all[0].name.as_str()), (1, "macOS"));
        let agent = &all[0].parts[0];
        assert_eq!((agent.status, agent.can_stop), (Status::Protected, false));
    }

    /// cargo test quits_calculator -- --ignored
    #[test]
    #[ignore = "opens and quits Calculator"]
    fn quits_calculator() {
        let running = || {
            output("/usr/bin/pgrep", &["-x", "Calculator"])
                .trim()
                .parse()
                .ok()
        };
        assert!(
            running().is_none(),
            "Calculator is already open, so leave it alone"
        );
        output("/usr/bin/open", &["-gj", "-a", "Calculator"]);
        std::thread::sleep(std::time::Duration::from_secs(4));
        crate::memory::testing::quit_holding(running().unwrap(), false).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(4));
        assert!(running().is_none());
    }
}
