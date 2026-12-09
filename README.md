# Acre

Acre shows what is filling your computer's storage and memory, biggest to smallest, and lets you safely clear what you don't need. Everything stays on your computer.

It runs on macOS and Windows. On Windows, the Trash is the Recycle Bin.

- **Storage:** a map of your files. Bigger box, more space. Click to select, double-click to go inside.
- **Clean up:** caches, old installers and build folders, sorted into "Safe to clear" and "Check first". "Remove another way" lists big items that only their own app should remove, with steps. Clearing something moves it to the Trash straight away, without asking, and you can undo the last move.
- **Trash:** go inside it like any folder and delete things one by one, or empty it all at once. Both delete for good, so both ask first. It only covers the Trash on the disk with your home folder.
- **Last scan:** the map is there when you open Acre again, with how old it is and a Scan again button. It's kept in `~/Library/Application Support/com.acre.desktop/last-scan`, or `%LOCALAPPDATA%\com.acre.desktop\last-scan` on Windows, which holds file names and sizes and which only your account can read.
- **Uninstall:** map the whole disk, select an app and uninstall it. On a Mac it moves to the Trash, and its settings and data stay. On Windows, Acre asks first and then starts the app's own uninstaller. If it can't tell which uninstaller is the right one, it opens Settings instead.
- **Memory:** a live map of running apps and their parts, with the ones that look idle marked. On Windows the boxes include memory that was squeezed or moved to the disk, so they're bigger than in Task Manager.
- **Acre for Chrome:** a small extension that puts unused tabs to sleep.

## Run it

```bash
vp install
bun run app:dev          # live window that updates as the code changes
bun run app:build        # finished app in src-tauri/target.noindex/release/bundle/macos
bun run extension:build  # Chrome extension in dist-extension
```

To add the extension, open `chrome://extensions`, turn on Developer mode, choose **Load unpacked** and pick `dist-extension`.

## Where things are

| Path                         | What it does                                                      |
| ---------------------------- | ----------------------------------------------------------------- |
| `src-tauri/src/rules.rs`     | Decides what may be cleared. Change this file with the most care. |
| `src-tauri/src/scan.rs`      | Measures a folder                                                 |
| `src-tauri/src/storage.rs`   | Storage commands, and the last check before the Trash             |
| `src-tauri/src/trash_can.rs` | Deletes from the Trash. The only thing that can't be undone.      |
| `src-tauri/src/saved.rs`     | Keeps the last scan                                               |
| `src-tauri/src/judge.rs`     | Groups processes into apps and decides what looks idle            |
| `src-tauri/src/memory.rs`    | Watches what's running, and the last check before closing it      |
| `src-tauri/src/mac/`         | Only for the Mac: files, Trash, its own rules, processes          |
| `src-tauri/src/windows/`     | Only for Windows: the same, and finding uninstallers (`apps.rs`)  |
| `src/`                       | The interface (Vue and TypeScript)                                |
| `src/lib/system.ts`          | What things are called on each system                             |
| `extension/`                 | The Chrome extension                                              |

`mac/` and `windows/` offer the same functions, so the shared code never asks which one it's on.

## Safety rules

- The interface sends item numbers from a scan, never file paths. Rust looks up the path and checks it again just before moving anything.
- On a Mac, outside the home folder, only whole apps in Applications can be removed, and only while they are closed. On Windows, Acre itself removes nothing outside the home folder.
- Anything in `~/Library`, `AppData` or a hidden folder is refused, unless a rule says it can be recreated.
- On Windows, Acre stops if something can't go in the Recycle Bin, because Windows would delete it for good.
- On Windows, Acre only starts an uninstaller that is in the app's own folder, or Windows Installer with the app's id. If two apps share a folder, it starts neither.
- Only whole apps and separate command-line tools can be closed. Parts of an app, the system itself and whatever Acre was started from cannot. On Windows, neither can Docker and Linux (WSL), because ending them suddenly could damage what's stored inside.

## Check it

```bash
vp check && vp test
cd src-tauri && cargo test && cargo clippy --all-targets
```

Some Rust tests are skipped by default because they act on the real computer, such as quitting Calculator. Each one says how to run it.

## Lessons learned

What went wrong while building Acre, and what the code does about it now. Most of these only showed up on a real computer, so test there as well as with made-up examples.

### Paths

- **One file, two names.** The Mac writes the same path as `/Users/x` and `/System/Volumes/Data/Users/x`. Windows writes `C:\x` and `\\?\C:\x`. Comparing two different forms once made Acre say a file "isn't in the Trash" when it was. Every path now goes through `normalise()` before it's compared, and tests cover both forms.
- **Finder's own note in the Trash** made an empty Trash look like "1 small file". Each system's `is_trash_note` leaves it out.

### Building for Windows

- The Windows version is compiled on a Mac (`x86_64-pc-windows-msvc`, linked with `rust-lld` against libraries copied from Visual Studio and the Windows SDK). Only testing and packaging run on the Windows PC. That PC was nearly out of memory, and its Rust was too old for Acre.
- PowerShell over SSH can hang and leave processes behind. Use cmd tools instead.
- In cmd, `if not exist X mkdir X & next` skips `next` as well. Put the `if` in brackets.
- An SSH login can't see the desktop, so anything with windows has to run from a temporary `schtasks /it` task.
- The silent installer (`/S`) does nothing while Acre is open. Close Acre first, then check that the installed file really changed.

### Memory

- **Count what closing an app gives back.** Windows' usual number counts only the memory in the chips, and leaves out what it has squeezed or moved to the disk. One tool showed 9 MB in the chips while holding over 1 GB. Acre uses each process's private memory on Windows and its footprint on the Mac, so the boxes match what closing an app frees.
- **Windows can run out before the chips do.** It has a limit on the memory it can promise to programs, the chips plus space on the disk. The pressure warning and the second line at the top of the Memory screen use that limit.
- **Process numbers are reused**, and on Windows a closed parent's number can belong to something newer. Acre compares start times before closing anything, and ignores a parent that started after its child.
- **A tool is never "the app".** If one Python script opens a window, quitting "Python" would also stop unrelated scripts. Tools are listed one by one instead.
- **Arguments can hold passwords**, so labels use only known flags and a script's file name.
- **Docker and Linux (WSL)** share one virtual computer. Ending it suddenly could damage what's stored inside, so Acre never closes it.

### Uninstalling on Windows

- **Check matches against a real computer.** Tests passed, but the real list of installed apps still found three wrong matches: a website installed with Edge claiming Edge's whole folder, one app's entry claiming another app's folder, and a tool installer claiming a folder that other tools share. The rules in `windows/apps.rs` now refuse:
  - an entry for one account that claims a folder shared by everyone
  - folders that sit inside one another
  - hidden folders
- **When unsure, send people to Settings.** Acre only starts an uninstaller found in the app's own folder, or Windows Installer with the app's id.
- **Some uninstallers don't ask.** Acre asks first, every time.
- **The Recycle Bin can quietly delete for good** when an item is too big for it. Acre watches for that moment and stops.

### Testing safely

- Quitting and uninstalling are tested with made-up apps: `pretend_window`, and `pretend_install` with its own made-up uninstaller. Nothing real is closed or removed.
- `real_memory` and `real_apps` only print what they find, so they're safe to run on anyone's computer.
