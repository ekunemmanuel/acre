//! Reads processes and app activity from Windows, and closes things when asked.

use super::files::normalise;
use crate::judge::{App, DEV_TOOLS, Fixed, Part, Proc, SYSTEM, World, file_name};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Win32::Foundation::{
    CloseHandle, E_ACCESSDENIED, FILETIME, HANDLE, HWND, LPARAM, STATUS_INFO_LENGTH_MISMATCH,
    WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWM_CLOAKED_SHELL, DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, MMDeviceEnumerator, eAll,
};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::Services::{
    CloseServiceHandle, ENUM_SERVICE_STATUS_PROCESSW, EnumServicesStatusExW, OpenSCManagerW,
    SC_ENUM_PROCESS_INFO, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_ACTIVE, SERVICE_WIN32,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
};
use windows::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow,
    GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, PostMessageW, WM_CLOSE, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, HSTRING, Interface, PWSTR};

pub const THE_SYSTEM: Fixed = Fixed {
    key: SYSTEM,
    name: "Windows",
    whole: "The system itself. Windows looks after this memory.",
    part: "Part of Windows.",
};
pub const SERVICE: &str = "A background service. Windows may start it again.";
pub const AWAKE: &str = "Playing sound or using the microphone.";
/// Only windows can be asked to close.
pub const NO_WINDOWS: Option<&str> =
    Some("If it has an icon near the clock, right-click that to quit it.");

const LINUX: Fixed = Fixed {
    key: "linux",
    name: "Docker and Linux",
    whole: "Docker and Linux (WSL), and the virtual computer they run in. To get the memory back, quit Docker from its icon near the clock and close Linux. Everything running in them stops.",
    part: "Part of Docker and Linux.",
};

/// Programs in the Windows folder that people open themselves. Everything else in
/// there is left alone.
const WINDOWS_APPS: &[&str] = &[
    "mspaint.exe",
    "notepad.exe",
    "snippingtool.exe",
    "systemsettings.exe",
    "write.exe",
];

/// Besides `DEV_TOOLS`. They run other people's work, so one of them is never "the app".
const TOOLS: &[&str] = &[
    "bash",
    "cargo",
    "cmd",
    "conhost",
    "dotnet",
    "git",
    "go",
    "javaw",
    "mintty",
    "nu",
    "openconsole",
    "powershell",
    "pwsh",
    "pythonw",
    "rustc",
    "sh",
    "ssh",
    "uv",
    "wsl",
];

/// Makers whose folder holds several apps.
const MAKERS: &[&str] = &[
    "adobe",
    "android",
    "bravesoftware",
    "bytedance",
    "common files",
    "easeus",
    "google",
    "jetbrains",
    "microsoft",
    "oracle",
    "postgresql",
    "softdeluxe",
    "videolan",
];

/// Where package managers and others keep programs that aren't apps.
const NOT_APPS: &[&str] = &[
    "bun",
    "fnm_multishells",
    "mise",
    "npm",
    "npm-cache",
    "nvm",
    "packages",
    "pnpm",
    "pypoetry",
    "python",
    "temp",
    "uv",
    "volta",
    "yarn",
];

fn windows_folder() -> &'static str {
    static FOLDER: OnceLock<String> = OnceLock::new();
    FOLDER.get_or_init(|| {
        let folder = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        format!("{}\\", folder.trim_end_matches('\\').to_lowercase())
    })
}

fn is_tool(name: &str) -> bool {
    let name = name.to_lowercase();
    DEV_TOOLS.contains(&name.as_str()) || TOOLS.contains(&name.as_str())
}

pub fn is_system_path(exe: &str) -> bool {
    let exe = exe.to_lowercase();
    exe.starts_with(windows_folder())
        || [
            r"\microsoft\edgewebview\",
            r"\microsoft\windows defender\",
            r"\program files\windows defender",
            r"\windowsapps\microsoftwindows.",
        ]
        .iter()
        .any(|p| exe.contains(p))
}

/// Docker and Linux share a virtual computer, which shows up as one big process.
/// Ending any of it suddenly could damage what's stored inside.
pub fn fixed(p: &Proc) -> Option<Fixed> {
    let exe = p.exe.to_lowercase();
    let linux = exe.is_empty() && p.name.to_lowercase().starts_with("vmmem")
        || exe.contains(r"\program files\docker\")
        || exe.contains(r"\program files\wsl\");
    linux.then_some(LINUX)
}

/// Many apps show their windows with a copy of Edge that Windows shares between them.
pub fn web_part(p: &Proc) -> Option<&'static str> {
    p.name
        .eq_ignore_ascii_case("msedgewebview2")
        .then_some("Web page helper")
}

/// The folder an app was installed in. `None` if programs in there aren't apps.
fn place(exe: &str) -> Option<&str> {
    let lower = exe.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('\\').collect();
    // How many folders lead to where the app's own folder is.
    let before = match parts.as_slice() {
        [_, "program files", "windowsapps", ..] => return up_to(exe, 4),
        [_, "program files" | "program files (x86)", ..] => 2,
        [_, "users", _, "appdata", "local", "programs", ..] => 6,
        [
            _,
            "users",
            _,
            "appdata",
            "local" | "locallow" | "roaming",
            x,
            ..,
        ] if !NOT_APPS.contains(x) => 5,
        _ => return None,
    };
    let maker = parts.get(before).is_some_and(|x| MAKERS.contains(x));
    up_to(exe, before + if maker { 2 } else { 1 })
}

/// The first `count` parts of a path, if there's more after them.
fn up_to(path: &str, count: usize) -> Option<&str> {
    path.match_indices('\\')
        .nth(count - 1)
        .map(|(i, _)| &path[..i])
}

/// Decides which app a process belongs to.
pub struct Sorter {
    /// Programs with a window, in small letters.
    open: HashSet<String>,
    /// How many different ones each folder has.
    in_place: HashMap<String, usize>,
    /// One spelling for each folder and program, because Windows accepts any.
    spelling: HashMap<String, String>,
}

impl Sorter {
    pub fn new(world: &World) -> Self {
        let asked: HashMap<u32, &App> = world
            .apps
            .iter()
            .filter(|a| a.can_ask)
            .map(|a| (a.pid, a))
            .collect();
        let mut sorter = Self {
            open: HashSet::new(),
            in_place: HashMap::new(),
            spelling: HashMap::new(),
        };
        let mut procs: Vec<&Proc> = world.procs.iter().collect();
        procs.sort_by_key(|p| p.pid);
        for p in procs {
            let lower = p.exe.to_lowercase();
            let place = place(&p.exe);
            for text in [Some(p.exe.as_str()), place].into_iter().flatten() {
                sorter
                    .spelling
                    .entry(text.to_lowercase())
                    .or_insert_with(|| text.to_owned());
            }
            let counts = asked
                .get(&p.pid)
                .is_some_and(|a| a.opened || !is_system_path(&lower));
            if counts
                && !is_tool(&p.name)
                && sorter.open.insert(lower)
                && let Some(place) = place
            {
                *sorter.in_place.entry(place.to_lowercase()).or_default() += 1;
            }
        }
        sorter
    }

    pub fn app_key(&self, p: &Proc) -> Option<String> {
        let exe = p.exe.to_lowercase();
        let spelled = |lower: &str| self.spelling.get(lower).cloned();
        let open = self.open.contains(&exe);
        if is_system_path(&exe) {
            return open.then(|| spelled(&exe)).flatten();
        }
        let Some(place) = place(&p.exe).map(str::to_lowercase) else {
            return open.then(|| spelled(&exe)).flatten();
        };
        match self.in_place.get(&place).copied().unwrap_or(0) {
            0 if is_tool(&p.name) => None,
            // Word and Excel, for example, share a folder.
            2.. if open => spelled(&exe),
            _ => spelled(&place),
        }
    }
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: it was opened by us and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Works for more processes than reading everything about them does.
fn program_of(pid: u32) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: `length` says how large the buffer is, and then how much was used.
    unsafe {
        let process = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let text = PWSTR(buffer.as_mut_ptr());
        QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, text, &mut length).ok()?;
    }
    Some(String::from_utf16_lossy(&buffer[..length as usize]))
}

/// All the memory each process keeps for itself. Task Manager's usual number leaves out
/// what Windows has squeezed or moved to the disk, which closing a program also frees.
fn private_memory() -> HashMap<u32, u64> {
    let mut found = HashMap::new();
    let mut buffer = vec![0u64; 64 * 1024];
    let size = loop {
        let bytes = (buffer.len() * 8) as u32;
        let mut used = 0;
        // SAFETY: the buffer is as large as `bytes` says.
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessInformation,
                buffer.as_mut_ptr().cast(),
                bytes,
                &mut used,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH && buffer.len() < 16 << 20 {
            buffer.resize(buffer.len() * 2, 0);
        } else if status.is_ok() {
            break (used as usize).min(buffer.len() * 8);
        } else {
            return found;
        }
    };
    let mut at = 0;
    while at + size_of::<SYSTEM_PROCESS_INFORMATION>() <= size {
        // SAFETY: a whole entry fits, as checked above. Every field can hold any value.
        let entry = unsafe {
            buffer
                .as_ptr()
                .cast::<u8>()
                .add(at)
                .cast::<SYSTEM_PROCESS_INFORMATION>()
                .read_unaligned()
        };
        found.insert(
            entry.UniqueProcessId.0 as usize as u32,
            entry.PrivatePageCount as u64,
        );
        if entry.NextEntryOffset == 0 {
            break;
        }
        at += entry.NextEntryOffset as usize;
    }
    found
}

fn performance() -> Option<PERFORMANCE_INFORMATION> {
    let mut info = PERFORMANCE_INFORMATION::default();
    let size = size_of_val(&info) as u32;
    // SAFETY: the size belongs to the structure.
    unsafe { GetPerformanceInfo(&mut info, size) }.ok()?;
    Some(info)
}

/// Counts the chips and the space Windows keeps on the disk as extra memory.
pub fn promised() -> Option<(u64, u64)> {
    let info = performance()?;
    let bytes = |pages: usize| (pages * info.PageSize) as u64;
    Some((bytes(info.CommitTotal), bytes(info.CommitLimit)))
}

/// "normal", "warning" or "critical". Programs also fail when Windows runs out of memory
/// it can promise, which can happen with some of the chips still free.
pub fn pressure() -> &'static str {
    performance().map_or("normal", |info| {
        how_tight(
            (info.PhysicalAvailable, info.PhysicalTotal),
            (
                info.CommitLimit.saturating_sub(info.CommitTotal),
                info.CommitLimit,
            ),
        )
    })
}

/// Each is what's left, and out of how much.
fn how_tight(chips: (usize, usize), promised: (usize, usize)) -> &'static str {
    let percent = |(left, total): (usize, usize)| left * 100 / total.max(1);
    match (percent(chips), percent(promised)) {
        (..5, _) | (_, ..4) => "critical",
        (..12, _) | (_, ..10) => "warning",
        _ => "normal",
    }
}

fn class_of(window: HWND) -> String {
    let mut name = [0u16; 128];
    // SAFETY: the length comes from the buffer itself.
    let length = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..length.max(0) as usize])
}

fn owner_of(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: a window that has closed leaves the number at 0.
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

/// Apps from the Microsoft Store are drawn inside a frame that belongs to Windows.
const FRAME: &str = "ApplicationFrameWindow";
const IN_FRAME: &str = "Windows.UI.Core.CoreWindow";

/// The process a window is really for.
fn process_of(window: HWND, class: &str) -> u32 {
    unsafe extern "system" fn look(child: HWND, found: LPARAM) -> BOOL {
        if class_of(child) != IN_FRAME {
            return true.into();
        }
        // SAFETY: `found` points to the number below, which outlives the search.
        unsafe { *(found.0 as *mut u32) = owner_of(child) };
        false.into()
    }
    let mut inside = 0u32;
    if class == FRAME {
        // SAFETY: `inside` outlives the call.
        let _ =
            unsafe { EnumChildWindows(Some(window), Some(look), LPARAM(&raw mut inside as isize)) };
    }
    if inside == 0 {
        owner_of(window)
    } else {
        inside
    }
}

struct Window {
    window: HWND,
    pid: u32,
}

/// Ordinary windows, including minimised ones. Reads no titles or contents.
fn open_windows() -> Vec<Window> {
    unsafe extern "system" fn add(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` points to the list below, which outlives the search.
        unsafe { (*(list.0 as *mut Vec<HWND>)).push(window) };
        true.into()
    }
    let mut all: Vec<HWND> = vec![];
    // SAFETY: `all` outlives the call.
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&raw mut all as isize)) };
    all.into_iter()
        .filter_map(|window| {
            let class = class_of(window);
            is_ordinary(window, &class).then(|| Window {
                window,
                pid: process_of(window, &class),
            })
        })
        .filter(|w| w.pid != 0)
        .collect()
}

fn is_ordinary(window: HWND, class: &str) -> bool {
    // A console's window is reported as belonging to whatever runs in it.
    if class == "ConsoleWindowClass" {
        return false;
    }
    let mut hidden = 0u32;
    let mut area = Default::default();
    // SAFETY: every call accepts a window that has since closed, and each value is
    // as large as the call expects.
    unsafe {
        if !IsWindowVisible(window).as_bool()
            || GetWindow(window, GW_OWNER).is_ok_and(|w| !w.is_invalid())
            || GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0
            || GetWindowTextLengthW(window) == 0
        {
            return false;
        }
        let _ = DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut hidden).cast(),
            size_of::<u32>() as u32,
        );
        // Windows hides those on other desktops, which still count. It also hides
        // what Store apps leave behind when they're closed, which doesn't.
        if hidden != 0 && (hidden != DWM_CLOAKED_SHELL || class == FRAME || class == IN_FRAME) {
            return false;
        }
        IsIconic(window).as_bool()
            || GetWindowRect(window, &mut area).is_ok()
                && area.right - area.left >= 100
                && area.bottom - area.top >= 100
    }
}

/// What a program calls itself, such as "Google Chrome" for chrome.exe.
fn description(exe: &str) -> Option<String> {
    let path = HSTRING::from(exe);
    // SAFETY: Windows returns places inside `data`, which lives until the text is copied.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()).ok()?;
        let find = |what: &HSTRING| {
            let (mut at, mut length) = (std::ptr::null_mut(), 0);
            let found = VerQueryValueW(data.as_ptr().cast(), what, &mut at, &mut length);
            (found.as_bool() && !at.is_null() && length > 0).then_some((at, length))
        };
        let (at, length) = find(&HSTRING::from(r"\VarFileInfo\Translation"))?;
        if length < 4 {
            return None;
        }
        let [language, letters] = at.cast::<[u16; 2]>().read_unaligned();
        let (at, length) = find(&HSTRING::from(format!(
            r"\StringFileInfo\{language:04x}{letters:04x}\FileDescription"
        )))?;
        let text = std::slice::from_raw_parts(at.cast::<u16>(), length as usize);
        let text = String::from_utf16_lossy(text);
        let text = text.trim_end_matches('\0').trim();
        (!text.is_empty() && text.chars().count() <= 40).then(|| text.to_owned())
    }
}

/// The name people know an app by.
fn name_of(exe: &str) -> String {
    let stem = file_name(exe).trim_end_matches(".exe");
    let name = store_name(exe)
        .or_else(|| description(exe))
        .unwrap_or_else(|| stem.to_owned());
    // What starts an app often has the same name with this added.
    name.trim_end_matches(".exe")
        .trim_end_matches(" Launcher")
        .to_owned()
}

/// Apps from the Microsoft Store have a list of facts beside them.
fn store_name(exe: &str) -> Option<String> {
    let folder = place(exe).filter(|p| p.to_lowercase().contains(r"\windowsapps\"))?;
    let facts = std::fs::read_to_string(Path::new(folder).join("AppxManifest.xml")).ok()?;
    let name = facts
        .split_once("<DisplayName>")?
        .1
        .split_once("</DisplayName>")?
        .0
        .trim();
    // Some only say where to find the name in each language.
    (!name.is_empty() && !name.starts_with("ms-resource:") && !name.contains('&'))
        .then(|| name.to_owned())
}

/// Everything playing or recording sound now.
fn using_sound() -> windows::core::Result<HashSet<u32>> {
    let mut pids = HashSet::new();
    // SAFETY: plain calls on objects Windows hands out, which free themselves.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = all.EnumAudioEndpoints(eAll, DEVICE_STATE_ACTIVE)?;
        for i in 0..devices.GetCount()? {
            let Ok(manager) = devices
                .Item(i)
                .and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
            else {
                continue;
            };
            let sessions = manager.GetSessionEnumerator()?;
            for j in 0..sessions.GetCount()? {
                let session = sessions.GetSession(j)?;
                if session.GetState()? == AudioSessionStateActive {
                    let session: IAudioSessionControl2 = session.cast()?;
                    pids.extend(session.GetProcessId().ok().filter(|&pid| pid != 0));
                }
            }
        }
    }
    Ok(pids)
}

/// One kind of address from the list of programs waiting for connections.
fn listening<Row: Copy>(
    family: u32,
    read: fn(&Row) -> (u32, u32),
    ports: &mut HashMap<u32, Vec<u16>>,
) {
    let mut buffer = vec![0u32; 4096];
    let mut size = (buffer.len() * 4) as u32;
    let ask = |buffer: &mut Vec<u32>, size: &mut u32| {
        let table = Some(buffer.as_mut_ptr().cast());
        // SAFETY: the buffer is at least as large as `size` says.
        unsafe { GetExtendedTcpTable(table, size, false, family, TCP_TABLE_OWNER_PID_LISTENER, 0) }
    };
    if ask(&mut buffer, &mut size) != 0 {
        // Now `size` says how much it needs.
        buffer.resize(size as usize / 4 + 1024, 0);
        size = (buffer.len() * 4) as u32;
        if ask(&mut buffer, &mut size) != 0 {
            return;
        }
    }
    let most = (buffer.len() * 4 - 4) / size_of::<Row>();
    let count = (buffer[0] as usize).min(most);
    // SAFETY: `count` rows follow the first number, and fit as checked above.
    // They are made of numbers no larger than those in the buffer.
    let rows = unsafe { std::slice::from_raw_parts(buffer.as_ptr().add(1).cast::<Row>(), count) };
    for row in rows {
        let (pid, port) = read(row);
        // Stored the way it's sent, with the larger half first.
        let port = u16::from_be(port as u16);
        let list = ports.entry(pid).or_default();
        if !list.contains(&port) {
            list.push(port);
        }
    }
}

fn ports() -> HashMap<u32, Vec<u16>> {
    let mut ports = HashMap::new();
    listening(
        AF_INET.0.into(),
        |r: &MIB_TCPROW_OWNER_PID| (r.dwOwningPid, r.dwLocalPort),
        &mut ports,
    );
    listening(
        AF_INET6.0.into(),
        |r: &MIB_TCP6ROW_OWNER_PID| (r.dwOwningPid, r.dwLocalPort),
        &mut ports,
    );
    ports
}

fn services() -> windows::core::Result<HashSet<u32>> {
    let mut pids = HashSet::new();
    // SAFETY: the buffer's size comes from the buffer, and holds `count` whole entries.
    unsafe {
        let manager = OpenSCManagerW(None, None, SC_MANAGER_ENUMERATE_SERVICE)?;
        let mut buffer = vec![0u64; 32 * 1024];
        let (mut more, mut resume) = (0, 0u32);
        loop {
            let mut count = 0;
            let bytes =
                std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast::<u8>(), buffer.len() * 8);
            let all = EnumServicesStatusExW(
                manager,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_ACTIVE,
                Some(bytes),
                &mut more,
                &mut count,
                Some(&mut resume),
                None,
            );
            let entries = buffer.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>();
            for i in 0..count as usize {
                pids.insert((*entries.add(i)).ServiceStatusProcess.dwProcessId);
            }
            if all.is_ok() || count == 0 {
                break;
            }
        }
        let _ = CloseServiceHandle(manager);
    }
    Ok(pids)
}

/// Fills in what the shared watcher can't read by itself.
pub struct Reader {
    /// Programs of processes that had to be asked about separately.
    programs: HashMap<(u32, u64), String>,
    /// By program.
    names: HashMap<String, String>,
}

impl Reader {
    pub fn new() -> Self {
        // For the list of what's using sound. It stays on for as long as the thread.
        // SAFETY: allowed on any thread, and harmless if it was already on.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            programs: HashMap::new(),
            names: HashMap::new(),
        }
    }

    pub fn complete(&mut self, procs: &mut [Proc]) {
        let memory = private_memory();
        let mut programs = HashMap::new();
        for p in procs.iter_mut() {
            if p.name.to_lowercase().ends_with(".exe") {
                p.name.truncate(p.name.len() - 4);
            }
            if let Some(&memory) = memory.get(&p.pid) {
                p.memory = memory;
            }
            if p.exe.is_empty() && p.pid > 4 {
                let id = (p.pid, p.started);
                let known = self.programs.remove(&id);
                p.exe = known.unwrap_or_else(|| program_of(p.pid).unwrap_or_default());
                programs.insert(id, p.exe.clone());
            }
            p.exe = normalise(Path::new(&p.exe)).display().to_string();
        }
        self.programs = programs;
        find_parents(procs);
    }

    /// Updates what's open, and returns the app in front.
    /// `all` includes what changes slowly and costs more to read.
    pub fn look(&mut self, world: &mut World, all: bool) -> Option<u32> {
        if all {
            world.keeping_awake = using_sound().unwrap_or_default();
            world.ports = ports();
            world.services = services().unwrap_or_default();
        }
        world.with_windows = open_windows().into_iter().map(|w| w.pid).collect();
        world.apps = find_apps(&world.procs, &world.with_windows);
        for app in &mut world.apps {
            let exe = world.procs.iter().find(|p| p.pid == app.pid);
            let exe = exe.map(|p| p.exe.as_str()).unwrap_or_default();
            if !self.names.contains_key(exe) {
                self.names.insert(exe.to_owned(), name_of(exe));
            }
            app.name.clone_from(&self.names[exe]);
        }
        // SAFETY: has no preconditions.
        let front = unsafe { GetForegroundWindow() };
        (!front.is_invalid())
            .then(|| process_of(front, &class_of(front)))
            .filter(|&pid| pid != 0)
    }
}

/// Windows keeps the number of a parent that has closed, and gives it to something else
/// later. A parent that's younger than its child isn't the parent.
fn find_parents(procs: &mut [Proc]) {
    let started: HashMap<u32, u64> = procs.iter().map(|p| (p.pid, p.started)).collect();
    for p in procs.iter_mut() {
        if started.get(&p.parent).is_none_or(|&s| s > p.started) {
            p.parent = 0;
        }
    }
    let up: HashMap<u32, (u32, bool)> = procs
        .iter()
        .map(|p| (p.pid, (p.parent, web_part(p).is_some())))
        .collect();
    for p in procs.iter_mut().filter(|p| web_part(p).is_some()) {
        for _ in 0..32 {
            match up.get(&p.responsible) {
                Some(&(parent, true)) => p.responsible = parent,
                _ => break,
            }
        }
    }
}

/// What has a window, and what runs without one from an app's folder.
fn find_apps(procs: &[Proc], with_windows: &HashSet<u32>) -> Vec<App> {
    let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let folder = |p: &Proc| place(&p.exe).map(str::to_lowercase);
    procs
        .iter()
        .filter(|p| web_part(p).is_none() && !is_tool(&p.name))
        .filter_map(|p| {
            let can_ask = with_windows.contains(&p.pid);
            // Its helpers were started by something in the same folder.
            let first = || {
                let mine = folder(p);
                p.mine && mine.is_some() && by_pid.get(&p.parent).and_then(|up| folder(up)) != mine
            };
            (can_ask || first()).then(|| App {
                pid: p.pid,
                visible: true,
                opened: can_ask
                    && (!is_system_path(&p.exe)
                        || WINDOWS_APPS.contains(&file_name(&p.exe).to_lowercase().as_str())),
                can_ask,
                ..App::default()
            })
        })
        .collect()
}

const AS_ADMINISTRATOR: &str =
    "Windows didn't allow it. It may be running as administrator, so close it yourself.";

/// Asks every window of the app to close, the same as clicking each X, or ends the app.
/// `parts` were checked just before.
pub fn quit(main: u32, parts: &[&Part], force: bool) -> Result<(), String> {
    if force {
        let (first, rest): (Vec<&Part>, Vec<&Part>) = parts.iter().partition(|p| p.pid == main);
        first.first().map_or(Ok(()), |p| end(p))?;
        for part in rest {
            // Most close by themselves once the app has.
            let _ = end(part);
        }
        return Ok(());
    }
    let mut outcome = Err("It has no window to close any more.".to_owned());
    for w in open_windows() {
        if parts.iter().any(|p| p.pid == w.pid) {
            // SAFETY: only puts a message in the window's queue.
            match unsafe { PostMessageW(Some(w.window), WM_CLOSE, WPARAM(0), LPARAM(0)) } {
                Ok(()) => outcome = Ok(()),
                Err(_) if outcome.is_ok() => {}
                Err(_) => outcome = Err(AS_ADMINISTRATOR.into()),
            }
        }
    }
    outcome
}

/// Windows has no way to ask a tool without a window, so `force` makes no difference.
pub fn stop(part: &Part, _force: bool) -> Result<(), String> {
    end(part)
}

fn end(part: &Part) -> Result<(), String> {
    let explain = |e: windows::core::Error| match e.code() {
        E_ACCESSDENIED => AS_ADMINISTRATOR.to_owned(),
        _ => e.message(),
    };
    let wanted = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION;
    // SAFETY: the process stays the same one for as long as it's open here, and its
    // start time is checked before it's ended.
    unsafe {
        let process = Handle(OpenProcess(wanted, false, part.pid).map_err(explain)?);
        let mut times = [FILETIME::default(); 4];
        let [started, ended, system, user] = &mut times;
        GetProcessTimes(process.0, started, ended, system, user).map_err(explain)?;
        let ticks = u64::from(started.dwHighDateTime) << 32 | u64::from(started.dwLowDateTime);
        if super::files::unix_seconds(ticks as i64) as u64 != part.started {
            return Err(crate::memory::GONE.into());
        }
        TerminateProcess(process.0, 1).map_err(explain)
    }
}

/// What the shared tests need to know about this system.
#[cfg(test)]
pub mod testing {
    pub const SERVICE: &str = r"C:\Windows\System32\svchost.exe";
    pub const CHROME: &str = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
    pub const CHROME_HELPER: &str =
        r"C:\Program Files\Google\Chrome\Application\120.0\notification_helper.exe";
    pub const EDITOR: &str = r"C:\Users\me\AppData\Local\Programs\Editor\editor.exe";
    pub const SHELL: &str = r"C:\Windows\System32\cmd.exe";
    pub const NODE: &str = r"C:\Program Files\nodejs\node.exe";
    pub const ACRE: &str = r"C:\Users\me\acre\target\debug\acre.exe";
    pub const WITH_PAGES: &str = r"C:\Users\me\AppData\Local\Reader\reader.exe";
    pub const WEB_PAGE: &str =
        r"C:\Program Files (x86)\Microsoft\EdgeWebView\Application\120.0\msedgewebview2.exe";
    pub const DESKTOP: &str = r"C:\Windows\explorer.exe";
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judge::{Group, Status, groups};

    fn proc(pid: u32, parent: u32, exe: &str) -> Proc {
        Proc {
            pid,
            parent,
            responsible: pid,
            started: 1000 + u64::from(pid),
            name: file_name(exe).trim_end_matches(".exe").into(),
            exe: if exe.contains('\\') {
                exe.into()
            } else {
                String::new()
            },
            mine: true,
            memory: 100,
            ..Proc::default()
        }
    }
    /// Names are the programs' own, because these files don't exist.
    fn sorted(mut procs: Vec<Proc>, windows: &[u32]) -> Vec<Group> {
        find_parents(&mut procs);
        let with_windows = windows.iter().copied().collect();
        let mut apps = find_apps(&procs, &with_windows);
        for app in &mut apps {
            let p = procs.iter().find(|p| p.pid == app.pid).unwrap();
            app.name.clone_from(&p.name);
        }
        let world = World {
            procs,
            apps,
            with_windows,
            ..World::default()
        };
        groups(&world, 100_000)
    }
    fn with(groups: &[Group], pid: u32) -> &Group {
        groups
            .iter()
            .find(|g| g.parts.iter().any(|p| p.pid == pid))
            .unwrap()
    }

    #[test]
    fn finds_the_folder_of_an_app() {
        for (exe, expected) in [
            (
                r"C:\Program Files\Obsidian\Obsidian.exe",
                Some(r"C:\Program Files\Obsidian"),
            ),
            (
                r"c:\program files\Google\Chrome\Application\chrome.exe",
                Some(r"c:\program files\Google\Chrome"),
            ),
            (
                r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code\Code.exe",
                Some(r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code"),
            ),
            (
                r"C:\Users\me\AppData\Roaming\Telegram Desktop\Telegram.exe",
                Some(r"C:\Users\me\AppData\Roaming\Telegram Desktop"),
            ),
            (
                r"C:\Program Files\WindowsApps\Maker.App_1.0_x64__1\App.exe",
                Some(r"C:\Program Files\WindowsApps\Maker.App_1.0_x64__1"),
            ),
            (r"C:\Program Files\loose.exe", None),
            (r"C:\Users\me\AppData\Local\Temp\x\setup.exe", None),
            (r"C:\Users\me\AppData\Roaming\npm\tool\esbuild.exe", None),
            (r"C:\Users\me\code\app.exe", None),
            ("", None),
        ] {
            assert_eq!(place(exe), expected, "{exe}");
        }
    }

    #[test]
    fn apps_that_share_a_folder_are_closed_apart() {
        let office = r"C:\Program Files\Microsoft Office\root\Office16";
        let procs = || {
            vec![
                proc(10, 0, &format!(r"{office}\WINWORD.EXE")),
                proc(11, 0, &format!(r"{office}\EXCEL.EXE")),
            ]
        };
        let both = sorted(procs(), &[10, 11]);
        assert_ne!(with(&both, 10).key, with(&both, 11).key);
        assert!(with(&both, 10).can_quit && with(&both, 11).can_quit);
    }

    #[test]
    fn a_tool_is_never_taken_for_an_app() {
        let python = r"C:\Users\me\AppData\Local\Programs\Python\Python313\python.exe";
        // One python shows a window. Quitting "Python" would close unrelated work too.
        let all = sorted(vec![proc(10, 0, python), proc(11, 0, python)], &[10]);
        let group = with(&all, 10);
        assert!(!group.can_quit && !group.can_force && group.parts.iter().all(|p| p.can_stop));
        // Its own copy inside an app is part of that app.
        let rider = r"C:\Program Files\JetBrains\Rider";
        let all = sorted(
            vec![
                proc(20, 0, &format!(r"{rider}\bin\rider64.exe")),
                proc(21, 20, &format!(r"{rider}\jbr\bin\java.exe")),
            ],
            &[20],
        );
        assert_eq!(with(&all, 21).parts.len(), 2);
        assert!(with(&all, 21).parts.iter().all(|p| !p.can_stop));
    }

    #[test]
    fn an_app_without_windows_can_only_be_forced() {
        let chat = r"C:\Users\me\AppData\Local\Chat\app-1.0\Chat.exe";
        let all = sorted(vec![proc(10, 0, chat), proc(11, 10, chat)], &[]);
        let group = with(&all, 11);
        assert_eq!((group.parts.len(), group.main), (2, Some(10)));
        assert!(!group.can_quit && group.can_force);
    }

    #[test]
    fn leaves_windows_docker_and_other_accounts_alone() {
        let mut service = proc(30, 0, r"C:\Program Files\PostgreSQL\18\bin\postgres.exe");
        service.mine = false;
        let all = sorted(
            vec![
                proc(10, 0, r"C:\Windows\explorer.exe"),
                proc(11, 0, r"C:\Windows\SystemApps\Search\SearchHost.exe"),
                proc(12, 0, r"C:\Windows\System32\cmd.exe"),
                proc(13, 0, r"C:\Windows\System32\notepad.exe"),
                proc(20, 0, "vmmemWSL"),
                proc(21, 0, r"C:\Program Files\Docker\Docker\Docker Desktop.exe"),
                service,
            ],
            &[10, 11, 13, 21],
        );
        for pid in [10, 11, 12, 20, 21, 30] {
            let group = with(&all, pid);
            assert!(!group.can_quit && !group.can_force, "{pid}");
            assert!(group.parts.iter().all(|p| !p.can_stop), "{pid}");
        }
        assert_eq!(with(&all, 12).name, "Windows");
        assert_eq!(with(&all, 20).status, Status::Protected);
        assert!(with(&all, 13).can_quit);
    }

    #[test]
    fn a_number_used_again_is_not_a_parent() {
        let mut procs = vec![proc(50, 0, "a"), proc(10, 50, "b"), proc(51, 50, "c")];
        find_parents(&mut procs);
        assert_eq!((procs[1].parent, procs[2].parent), (0, 50));
    }

    #[test]
    fn web_helpers_belong_to_the_app_that_started_them() {
        let page = testing::WEB_PAGE;
        let mut procs = vec![
            proc(10, 0, testing::WITH_PAGES),
            proc(11, 10, page),
            proc(12, 11, page),
        ];
        find_parents(&mut procs);
        assert_eq!((procs[1].responsible, procs[2].responsible), (10, 10));
    }

    #[test]
    fn tight_when_either_kind_runs_out() {
        assert_eq!(how_tight((50, 100), (50, 100)), "normal");
        assert_eq!(how_tight((10, 100), (50, 100)), "warning");
        assert_eq!(how_tight((50, 100), (8, 100)), "warning");
        // A real PC while this was written: 33.4 of 34.1 GB promised.
        assert_eq!(how_tight((30, 100), (7, 341)), "critical");
    }

    #[test]
    fn reads_this_pc() {
        let me = std::process::id();
        assert!(private_memory()[&me] > 100_000);
        let (used, limit) = promised().unwrap();
        assert!(used > 1 << 30 && used <= limit);
        assert!(program_of(me).unwrap().ends_with(".exe"));
        assert!(!services().unwrap().is_empty());
        let open = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = open.local_addr().unwrap().port();
        assert!(ports()[&me].contains(&port));
        let explorer = format!("{}explorer.exe", windows_folder());
        assert!(description(&explorer).is_some());
    }

    #[test]
    #[ignore = "only a helper for the test below"]
    fn pretend_window() {
        use windows::Win32::UI::WindowsAndMessaging::*;
        use windows::core::w;
        // SAFETY: an ordinary window, used only on this thread.
        unsafe {
            let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
            let title = w!("Acre test, closes by itself");
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                title,
                style,
                50,
                50,
                300,
                200,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let mut message = MSG::default();
            while IsWindow(Some(window)).as_bool() {
                if GetMessageW(&mut message, None, 0, 0).as_bool() {
                    DispatchMessageW(&message);
                }
            }
        }
    }

    /// With a made-up app, from finding its window to closing it.
    #[test]
    fn closes_a_real_window() {
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("acre-pretend.exe");
        let own = std::env::current_exe().unwrap();
        std::fs::copy(&own, &app).unwrap();
        let manifest = own.with_extension("exe.manifest");
        if manifest.exists() {
            std::fs::copy(manifest, app.with_extension("exe.manifest")).unwrap();
        }
        for force in [false, true] {
            let mut child = std::process::Command::new(&app)
                .args(["--ignored", "--exact"])
                .arg("system::processes::tests::pretend_window")
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let start = Instant::now();
            while !open_windows().iter().any(|w| w.pid == child.id()) {
                assert!(start.elapsed() < Duration::from_secs(10), "no window");
                std::thread::sleep(Duration::from_millis(100));
            }
            let asked = crate::memory::testing::quit_holding(child.id(), force);
            while asked.is_ok()
                && child.try_wait().unwrap().is_none()
                && start.elapsed() < Duration::from_secs(20)
            {
                std::thread::sleep(Duration::from_millis(100));
            }
            let ended = child.try_wait().unwrap();
            let _ = child.kill();
            let _ = child.wait();
            assert_eq!(asked, Ok(()));
            // Asked nicely it finishes well, and forced it doesn't.
            assert_eq!(ended.map(|e| e.success()), Some(!force));
        }
    }
}
