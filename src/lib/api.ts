import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open as pickPath } from "@tauri-apps/plugin-dialog";
import type { Tone } from "./treemap";

export type Kind = "folder" | "file" | "small" | "locked";

export interface Item {
  id: number;
  name: string;
  size: number;
  files: number;
  modified: number;
  kind: Kind;
  safety: Tone;
  reason: string;
  /** How to remove it, when Acre can't. */
  steps: string | null;
  /** A whole app, which can be uninstalled. */
  app: boolean;
  /** The Trash, or something in it. */
  trashed: boolean;
  /** The app to uninstall from here with its own uninstaller. Only on Windows. */
  uninstall: string | null;
  children: Item[];
  rest_size: number;
  rest_count: number;
}

export interface Folder {
  path: string;
  trail: { id: number; name: string }[];
  item: Item;
}

export interface Suggestion {
  id: number;
  name: string;
  folder: string;
  size: number;
  modified: number;
  kind: Kind;
  safety: Tone;
  reason: string;
  /** How to remove it, when Acre can't. */
  steps: string | null;
  /** A whole app, which can be uninstalled. */
  app: boolean;
  /** The Trash, or something in it. */
  trashed: boolean;
}

export interface Scan {
  scan: number;
  files: number;
  bytes: number;
  locked: number;
  /** When it was scanned, in seconds since 1970. */
  at: number;
  root: string;
  /** Only a look in the Trash. */
  trash_only: boolean;
  /** Another map is waiting behind this one. */
  can_go_back: boolean;
}

export interface Trashed {
  id: number;
  name: string;
  size: number;
  error: string | null;
}

export interface TrashInfo {
  /** Which look at the Trash this was. Emptying deletes exactly what it listed. */
  showing: number;
  /** The Trash on the current map, if it's on there. */
  on_map: number | null;
  map_changed: boolean;
  items: number;
  size: number;
  biggest: { name: string; size: number }[];
}

export type Status = "idle" | "active" | "quiet" | "protected";

export interface Part {
  pid: number;
  started: number;
  label: string;
  memory: number;
  cpu: number;
  status: Status;
  reason: string;
  detail: string;
  can_stop: boolean;
}

export interface Group {
  key: string;
  name: string;
  memory: number;
  cpu: number;
  status: Status;
  reason: string;
  can_quit: boolean;
  /** Can be made to close, even when it can't be asked. */
  can_force: boolean;
  parts: Part[];
}

export interface MemorySnapshot {
  total: number;
  used: number;
  swap: number;
  /** Memory promised to programs, and the most there can be. Only Windows has a limit. */
  promised: [number, number] | null;
  pressure: "normal" | "warning" | "critical";
  watching_for: number;
  groups: Group[];
}

export type Target = { kind: "home" | "disk" | "trash" } | { kind: "folder"; path: string };

export interface ScanProgress {
  files: number;
  bytes: number;
}

/** Outside the app, during development only, made-up data stands in for the computer. */
async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (import.meta.env.DEV && !isTauri()) {
    const { demo } = await import("./demo");
    return demo(command, args) as Promise<T>;
  }
  return invoke<T>(command, args);
}

export const api = {
  diskInfo: () => call<{ total: number; free: number }>("disk_info"),
  startScan: (target: Target) => call<Scan | null>("start_scan", { target }),
  cancelScan: () => call<void>("cancel_scan"),
  openFolder: (scan: number, id: number) => call<Folder>("open_folder", { scan, id }),
  suggestions: (scan: number) => call<Suggestion[]>("suggestions", { scan }),
  moveToTrash: (scan: number, ids: number[]) => call<Trashed[]>("move_to_trash", { scan, ids }),
  undoTrash: () => call<Trashed[]>("undo_trash"),
  deleteForever: (scan: number, id: number) => call<void>("delete_forever", { scan, id }),
  lastScan: () => call<Scan | null>("last_scan"),
  backToMap: () => call<Scan | null>("back_to_map"),
  trashInfo: () => call<TrashInfo | null>("trash_info"),
  emptyTrash: (showing: number) => call<number>("empty_trash", { showing }),
  showInFinder: (scan: number, id: number) => call<void>("show_in_finder", { scan, id }),
  openTrashInFinder: () => call<void>("open_trash"),
  /** Starts the app's own uninstaller and returns the app's name. */
  uninstallApp: (scan: number, id: number) => call<string>("uninstall_app", { scan, id }),
  /** "left" means it's uninstalled, with files still in its folder. */
  uninstallProgress: () => call<"open" | "gone" | "left">("uninstall_progress"),
  openAppList: () => call<void>("open_app_list"),
  openDiskAccessSettings: () => call<void>("open_disk_access_settings"),
  memory: () => call<MemorySnapshot | null>("memory_snapshot"),
  quitApp: (key: string, force: boolean) => call<void>("quit_app", { key, force }),
  stopProcess: (part: Part, force: boolean) =>
    call<void>("stop_process", { pid: part.pid, started: part.started, force }),
};

export async function onScanProgress(handler: (p: ScanProgress) => void): Promise<() => void> {
  if (!isTauri()) return () => {};
  return listen<ScanProgress>("scan-progress", (event) => handler(event.payload));
}

export async function pickFolder(): Promise<string | null> {
  if (!isTauri()) return null;
  return pickPath({ directory: true, title: "Choose a folder to map" });
}

export const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
