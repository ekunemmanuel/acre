/** Made-up data for looking at the interface in a normal browser. Never part of the app. */
import type { Folder, Group, Item, MemorySnapshot, Part, Status, Suggestion } from "./api";
import { isWindows, words } from "./system";
import type { Tone } from "./treemap";

const GB = 1e9;
const now = Date.now() / 1000;
let nextId = 0;

function item(name: string, safety: Tone, size: number, children: Item[] = [], reason = ""): Item {
  return {
    id: nextId++,
    name,
    size: children.length ? children.reduce((s, c) => s + c.size, 0) : size * GB,
    files: Math.round(size * 900) + 1,
    modified: now - 86_400 * (nextId * 13),
    kind: children.length ? "folder" : "file",
    safety,
    reason: reason || "Example item.",
    steps: safety === "elsewhere" ? "Example steps for removing it the right way." : null,
    app: name.endsWith(".app"),
    trashed: false,
    uninstall: null,
    children,
    rest_size: 0,
    rest_count: 0,
  };
}

const root = item("example", "keep", 0, [
  item("Library", "keep", 0, [
    item("Application Support", "keep", 0, [
      item("Containers", "elsewhere", 14),
      item("Chat", "keep", 6),
    ]),
    item("Caches", "keep", 0, [
      item("Browser", "safe", 7),
      item("Homebrew", "safe", 4),
      item("Music", "safe", 2),
    ]),
  ]),
  item("Developer", "keep", 0, [
    item("website", "yours", 0, [item("node_modules", "safe", 3), item("video.mov", "yours", 5)]),
    item("engine", "yours", 0, [item("target", "safe", 11), item("assets", "yours", 2)]),
    item("a-project-with-a-really-long-folder-name", "yours", 4),
  ]),
  item("Downloads", "keep", 0, [item("Installer.dmg", "check", 6), item("old.zip", "check", 3)]),
  item("Movies", "keep", 0, [item("holiday.mov", "yours", 12), item("wedding.mov", "check", 9)]),
  item("Photos", "elsewhere", 8),
  isWindows
    ? item("Program Files", "keep", 0, [
        { ...item("Rider", "elsewhere", 6.7), app: true, uninstall: "Rider 2026.2" },
        { ...item("Office", "elsewhere", 3), app: true },
      ])
    : item("Applications", "keep", 0, [
        item("Rider.app", "yours", 6.7),
        item("Notes.app", "yours", 1),
      ]),
]);

const LONG = "Some.Old.Series.With.A.Very.Long.Name.And.No.Spaces.S01.1080p.WEB-DL.x264-EXAMPLE";
const trash = item("Trash", "elsewhere", 0, [
  item(LONG, "elsewhere", 0, [
    item("Episode 1.mkv", "elsewhere", 6),
    item("Episode 2.mkv", "elsewhere", 5),
  ]),
  item("backup.zip", "elsewhere", 2),
]);
(function throwOut(at: Item) {
  at.trashed = true;
  if (at !== trash) at.steps = null;
  at.children.forEach(throwOut);
})(trash);
root.children.push(trash);
root.size += trash.size;

// Like the real scan, the outermost folder is number 0.
nextId = 0;
(function number(at: Item) {
  at.id = nextId++;
  at.children.forEach(number);
})(root);

function find(id: number, at = root, trail: Item[] = []): Item[] | null {
  const here = [...trail, at];
  if (at.id === id) return here;
  for (const child of at.children) {
    const found = find(id, child, here);
    if (found) return found;
  }
  return null;
}

function clutter(at: Item, folder: string): Suggestion[] {
  if (["safe", "check", "elsewhere"].includes(at.safety)) return [{ ...at, folder }];
  return at.children.flatMap((c) => clutter(c, `${folder}/${at.name}`));
}

const MB = 1024 ** 2;
let nextPid = 100;
function group(name: string, status: Status, reason: string, parts: [string, number][]): Group {
  const tool = name === "node";
  const list: Part[] = parts.map(([label, size]) => ({
    pid: nextPid++,
    started: now - 9000,
    label,
    memory: size * MB,
    cpu: 0.2,
    status: status === "idle" || tool ? "idle" : "quiet",
    reason: tool ? "What started it has closed." : "Part of the app.",
    detail: tool ? "local server on port 5173, in /example/website" : "",
    can_stop: tool,
  }));
  return {
    key: name,
    name,
    memory: list.reduce((sum, p) => sum + p.memory, 0),
    cpu: 0.6,
    status,
    reason,
    can_quit: !tool && status !== "protected" && name !== "Chat",
    can_force: !tool && status !== "protected",
    parts: list,
  };
}
const memory: MemorySnapshot = {
  total: 16 * 1024 * MB,
  used: 11 * 1024 * MB,
  swap: 722 * MB,
  promised: isWindows ? [24 * 1024 * MB, 32 * 1024 * MB] : null,
  pressure: "normal",
  watching_for: 11_000,
  groups: [
    group("Editor", "active", "You're using it now.", [
      ["Page or window", 1400],
      ["The app itself", 600],
      ["Helper", 900],
      ["Graphics", 300],
    ]),
    group("Browser", "quiet", "Not used for at least 20 minutes.", [
      ["Page or window", 700],
      ["Page or window", 420],
      ["Page or window", 310],
      ["The app itself", 326],
      ["Extension", 145],
      ["Graphics", 96],
    ]),
    group("Chat", "quiet", "Runs in the background.", [["The app itself", 380]]),
    group(words.system, "protected", "The system itself.", [
      ["WindowServer", 700],
      ["Finder", 200],
      ["Spotlight", 190],
      ["Dock", 80],
    ]),
    group("Design", "idle", "Not used for at least 3 hours.", [
      ["Page or window", 600],
      ["The app itself", 260],
    ]),
    group("node", "quiet", "2 of 2 look left over. Look inside.", [
      ["node vite.js", 310],
      ["node server.js", 206],
    ]),
  ],
};

let trashFull = true;

export async function demo(command: string, args: Record<string, unknown> = {}): Promise<unknown> {
  switch (command) {
    case "disk_info":
      return { total: 500 * GB, free: 139 * GB };
    case "start_scan":
      return {
        scan: 1,
        files: 1_204_331,
        bytes: root.size,
        locked: 12,
        at: now,
        root: "/example",
        trash_only: false,
        can_go_back: false,
      };
    case "open_folder": {
      const trail = find(args.id as number) ?? [root];
      return {
        path: "/example",
        trail: trail.map(({ id, name }) => ({ id, name })),
        item: trail[trail.length - 1],
      } as Folder;
    }
    case "suggestions":
      return clutter(root, "").sort((a, b) => b.size - a.size);
    case "move_to_trash":
      return (args.ids as number[]).map((id) => ({ id, name: "Example", size: GB, error: null }));
    case "trash_info":
      return trashFull
        ? {
            showing: 1,
            on_map: trash.id,
            map_changed: false,
            items: 37,
            size: trash.size,
            biggest: trash.children.map(({ name, size }) => ({ name, size })),
          }
        : { showing: 2, on_map: trash.id, map_changed: true, items: 0, size: 0, biggest: [] };
    case "empty_trash":
      trashFull = false;
      return 0;
    case "undo_trash":
      return [{ id: 1, name: "Example", size: GB, error: null }];
    case "uninstall_app":
      return "Rider 2026.2";
    case "uninstall_progress":
      return "left";
    case "memory_snapshot":
      return structuredClone(memory);
    default:
      return null;
  }
}
