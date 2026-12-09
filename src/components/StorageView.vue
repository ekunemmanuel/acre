<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import {
  api,
  message,
  onScanProgress,
  pickFolder,
  type Folder,
  type Item,
  type Scan,
  type Suggestion,
  type Target,
  type Trashed,
  type TrashInfo,
} from "../lib/api";
import { ago, count, diskSize, share } from "../lib/format";
import { isWindows, words } from "../lib/system";
import type { Tile, Tone } from "../lib/treemap";
import CleanupList from "./CleanupList.vue";
import ConfirmDialog from "./ConfirmDialog.vue";
import NoticeBar from "./NoticeBar.vue";
import ToneBadge from "./ToneBadge.vue";
import TreeMap from "./TreeMap.vue";

const LABELS: Record<Tone, string> = {
  safe: "Safe to clear",
  check: "Check first",
  yours: "Yours",
  elsewhere: "Remove another way",
  keep: "Needed",
};
const TONES: Tone[] = ["safe", "check", "yours", "elsewhere", "keep"];

const disk = ref<{ total: number; free: number } | null>(null);
const scan = ref<Scan | null>(null);
const scanning = ref(false);
const progress = ref({ files: 0, bytes: 0 });
const folder = ref<Folder | null>(null);
const selectedId = ref<number | null>(null);
const suggestions = ref<Suggestion[]>([]);
const tab = ref<"map" | "clean">("map");
const error = ref("");
/** What the last move or undo did. `id` gives each one its own countdown. */
const result = ref<{
  id: number;
  undone: boolean;
  moved: Trashed[];
  failed: Trashed[];
} | null>(null);
const NOTICE_SECONDS = 5;
let results = 0;
/** Busy moving, putting back or deleting. */
const moving = ref(false);

async function attempt(work: () => Promise<void>) {
  error.value = "";
  try {
    await work();
  } catch (e) {
    error.value = message(e);
  }
}

const refreshDisk = () => attempt(async () => void (disk.value = await api.diskInfo()));

async function show(done: Scan) {
  scan.value = done;
  tab.value = "map";
  await go(0);
  suggestions.value = await api.suggestions(done.scan);
}

/** True until the map from last time is back, or there turns out to be none. */
const opening = ref(true);
async function openLastScan() {
  await attempt(async () => {
    const last = await api.lastScan();
    if (last) await show(last);
  });
  opening.value = false;
  await refreshTrash();
}

async function start(target: Target) {
  if (scanning.value) return;
  scanning.value = true;
  progress.value = { files: 0, bytes: 0 };
  result.value = null;
  await attempt(async () => {
    const done = await api.startScan(target);
    if (done) await show(done);
  });
  scanning.value = false;
  await refreshDiskQuietly();
}
function scanAgain() {
  const { trash_only, root } = scan.value!;
  return start(trash_only ? { kind: "trash" } : { kind: "folder", path: root });
}
async function refreshDiskQuietly() {
  disk.value = await api.diskInfo().catch(() => disk.value);
  await refreshTrash();
}
/** The system's folder window can take a moment to appear. */
const picking = ref(false);
async function startFolder() {
  if (picking.value) return;
  picking.value = true;
  await attempt(async () => {
    const path = await pickFolder().finally(() => (picking.value = false));
    if (path) await start({ kind: "folder", path });
  });
}

async function go(id: number) {
  if (!scan.value) return;
  folder.value = await api.openFolder(scan.value.scan, id);
  selectedId.value = null;
}
const open = (id: number) => attempt(() => go(id));

const items = computed(() => {
  const all = new Map<number, Item>();
  const visit = (item: Item) => {
    all.set(item.id, item);
    item.children.forEach(visit);
  };
  if (folder.value) visit(folder.value.item);
  return all;
});

function toTiles(parent: Item): Tile[] {
  const tiles: Tile[] = parent.children.map((item) => ({
    key: String(item.id),
    label: item.name,
    value: item.size,
    tone: item.safety,
    children: toTiles(item),
  }));
  if (parent.rest_size > 0 && tiles.length > 0) {
    tiles.push({
      key: `rest-${parent.id}`,
      label: `${count(parent.rest_count)} smaller items`,
      value: parent.rest_size,
      tone: parent.safety,
    });
  }
  return tiles;
}
const tiles = computed(() => (folder.value ? toTiles(folder.value.item) : []));

const current = computed(() => {
  const item = selectedId.value === null ? undefined : items.value.get(selectedId.value);
  return item ?? folder.value?.item ?? null;
});
const canOpen = (item: Item) => item.kind === "folder" && item.size > 0;
const canTrash = (item: Item) =>
  (item.kind === "folder" || item.kind === "file") &&
  (item.safety === "safe" || item.safety === "check" || item.safety === "yours");
/** Something in the Trash. The Trash itself comes with steps, and is emptied instead. */
const canDelete = (item: Item) =>
  (item.kind === "folder" || item.kind === "file") && item.trashed && !item.steps;
const toneLabel = (item: Item) => (item.trashed ? `In the ${words.trash}` : LABELS[item.safety]);
const appName = (name: string) => name.replace(/\.app$/, "");

function select(key: string) {
  const id = Number(key.replace("rest-", ""));
  selectedId.value = items.value.has(id) ? id : null;
}
function openKey(key: string) {
  const item = items.value.get(Number(key.replace("rest-", "")));
  if (!item) return;
  // Double-clicking a file opens the folder it is in.
  if (canOpen(item)) void open(item.id);
  else {
    const parent = [...items.value.values()].find((i) => i.children.includes(item));
    if (parent && parent.id !== folder.value?.item.id) void open(parent.id);
  }
}
function describe(key: string): string {
  if (key.startsWith("rest-")) return "Too small to draw one by one";
  const item = items.value.get(Number(key));
  return item ? `${toneLabel(item)}. ${item.reason}` : "";
}
function goUp() {
  const trail = folder.value?.trail;
  if (trail && trail.length > 1) void open(trail[trail.length - 2]!.id);
  else if (scan.value?.can_go_back) void backToMap();
}
/** The folder that was open when a look in the Trash replaced the map. */
let leftAt = 0;
const backToMap = () =>
  attempt(async () => {
    const map = await api.backToMap();
    if (!map) return;
    await show(map);
    await go(leftAt).catch(() => go(0));
    await refreshTrash();
  });
function onKey(event: KeyboardEvent) {
  if (
    deleting.value ||
    askingToEmpty.value ||
    askingToUninstall.value ||
    tab.value !== "map" ||
    scanning.value ||
    !folder.value
  )
    return;
  if (
    event.key === "Escape" ||
    ((isWindows ? event.altKey : event.metaKey) && event.key === "ArrowUp")
  ) {
    event.preventDefault();
    if (selectedId.value !== null && event.key === "Escape") selectedId.value = null;
    else goUp();
  }
}

const clearable = computed(() =>
  suggestions.value.filter((s) => s.safety === "safe").reduce((sum, s) => sum + s.size, 0),
);

/** `null` until known, and when the system won't let Acre look inside. */
const trashInfo = ref<TrashInfo | null>(null);
const askingToEmpty = ref<TrashInfo | null>(null);
const emptying = ref(false);
const emptied = ref<{ id: number; size: number; left: number } | null>(null);
const deleting = ref<Item | null>(null);

const askingToUninstall = ref<Item | null>(null);
/** An app whose own uninstaller was started. */
const uninstalling = ref<{ id: number; name: string; state: "open" | "gone" | "left" } | null>(
  null,
);
let uninstallCheck: ReturnType<typeof setTimeout> | undefined;

async function uninstall() {
  const item = askingToUninstall.value;
  askingToUninstall.value = null;
  if (!item || !scan.value || moving.value) return;
  const id = scan.value.scan;
  moving.value = true;
  clearTimeout(uninstallCheck);
  uninstalling.value = null;
  await attempt(async () => {
    const name = await api.uninstallApp(id, item.id);
    uninstalling.value = { id: ++results, name, state: "open" };
    followUninstall(name);
  });
  moving.value = false;
}
/** Uninstallers finish on their own time, and some keep deleting for a while at the end. */
function followUninstall(name: string, timesLeft = 0) {
  uninstallCheck = setTimeout(async () => {
    const state = await api.uninstallProgress().catch(() => "open" as const);
    if (state === "open") return followUninstall(name);
    if (state === "left" && timesLeft < 4) return followUninstall(name, timesLeft + 1);
    uninstalling.value = { id: ++results, name, state };
    await attempt(reload);
    await refreshDiskQuietly();
  }, 2000);
}

async function refreshTrash() {
  // A fresh look would replace the one being asked about, or the map being worked on.
  if (askingToEmpty.value || deleting.value || emptying.value) return;
  if (moving.value || scanning.value || opening.value) return;
  trashInfo.value = await api.trashInfo().catch(() => null);
  if (trashInfo.value?.map_changed) await attempt(reload);
}

/** Shows the same folder again after the map changed, or the nearest one still there. */
async function reload() {
  if (!scan.value || !folder.value) return;
  const selected = selectedId.value;
  const trash = trashInfo.value?.on_map;
  const fallback = folder.value.item.trashed && typeof trash === "number" ? trash : 0;
  await go(folder.value.item.id).catch(() => go(fallback));
  if (selected !== null && items.value.has(selected)) selectedId.value = selected;
  suggestions.value = await api.suggestions(scan.value.scan);
}

async function openTrash() {
  await refreshTrash();
  // The system won't let Acre look inside, but its own file manager can.
  if (!trashInfo.value) return attempt(api.openTrashInFinder);
  const { on_map } = trashInfo.value;
  if (!scan.value || on_map === null) {
    if (scan.value && !scan.value.trash_only) leftAt = folder.value?.item.id ?? 0;
    return start({ kind: "trash" });
  }
  tab.value = "map";
  await open(on_map);
}
function lookInside() {
  askingToEmpty.value = null;
  void openTrash();
}

const askToEmpty = () =>
  attempt(async () => {
    await refreshTrash();
    if (trashInfo.value?.items) askingToEmpty.value = trashInfo.value;
  });

async function emptyTrash() {
  const asked = askingToEmpty.value;
  askingToEmpty.value = null;
  if (!asked || emptying.value) return;
  emptying.value = true;
  // What's deleted can't be put back, so Undo has to go.
  result.value = null;
  emptied.value = null;
  await attempt(async () => {
    const left = await api.emptyTrash(asked.showing);
    const after = await api.trashInfo();
    trashInfo.value = after;
    const size = Math.max(0, asked.size - (after?.size ?? 0));
    emptied.value = { id: ++results, size, left };
    await reload();
  });
  emptying.value = false;
  await refreshDiskQuietly();
}

async function deleteForever() {
  const item = deleting.value;
  deleting.value = null;
  if (!item || !scan.value || !folder.value || moving.value) return;
  const { trail, item: at } = folder.value;
  const id = scan.value.scan;
  moving.value = true;
  // Undo may have been for this very item.
  result.value = null;
  emptied.value = null;
  await attempt(async () => {
    await api.deleteForever(id, item.id);
    emptied.value = { id: ++results, size: item.size, left: 0 };
    await go(item.id === at.id ? trail[trail.length - 2]!.id : at.id);
    suggestions.value = await api.suggestions(id);
  });
  moving.value = false;
  await refreshDiskQuietly();
}

function showResult(done: Trashed[], undone: boolean): Trashed[] {
  const moved = done.filter((d) => !d.error);
  result.value = { id: ++results, undone, moved, failed: done.filter((d) => d.error) };
  return moved;
}
const summary = computed(() => {
  if (!result.value?.moved.length) return "";
  const { moved, undone } = result.value;
  const what = moved.length === 1 ? appName(moved[0]!.name) : `${moved.length} items`;
  const size = diskSize(moved.reduce((sum, d) => sum + d.size, 0));
  return undone
    ? `Put back ${what}.`
    : `Moved ${what} to the ${words.trash}. Empty it to free ${size}.`;
});

async function undo() {
  if (moving.value) return;
  result.value = null;
  moving.value = true;
  await attempt(async () => {
    const at = folder.value?.item.id;
    showResult(await api.undoTrash(), true);
    if (!scan.value) return;
    if (at !== undefined) await go(at);
    suggestions.value = await api.suggestions(scan.value.scan);
  });
  moving.value = false;
  await refreshDiskQuietly();
}

/** Doesn't ask first, because it can be undone. */
async function trash(ids: number[]) {
  if (moving.value || !scan.value || !folder.value) return;
  const at = folder.value;
  const id = scan.value.scan;
  moving.value = true;
  await attempt(async () => {
    const done = await api.moveToTrash(id, ids);
    const moved = showResult(done, false);
    // The folder on screen may have been moved itself, so fall back to one above it.
    const gone = new Set(moved.map((d) => d.id));
    const cut = at.trail.findIndex((t) => gone.has(t.id));
    await go(cut > 0 ? at.trail[cut - 1]!.id : at.item.id);
    // Keep something that couldn't be moved selected, so Show in Finder is one click away.
    const stuck = done.find((d) => d.error);
    if (stuck && items.value.has(stuck.id)) selectedId.value = stuck.id;
    suggestions.value = await api.suggestions(id);
  });
  moving.value = false;
  await refreshDiskQuietly();
}

/** Keeps "Scanned 5 minutes ago" true while the window stays open. */
const clock = ref(Date.now() / 1000);
let ticking: ReturnType<typeof setInterval> | undefined;
let stopListening = () => {};
onMounted(async () => {
  window.addEventListener("keydown", onKey);
  window.addEventListener("focus", refreshTrash);
  void refreshDisk();
  void openLastScan();
  ticking = setInterval(() => (clock.value = Date.now() / 1000), 30_000);
  stopListening = await onScanProgress((p) => (progress.value = p));
});
onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKey);
  window.removeEventListener("focus", refreshTrash);
  clearInterval(ticking);
  clearTimeout(uninstallCheck);
  stopListening();
});
</script>

<template>
  <section class="storage">
    <header class="row top">
      <div class="disk grow">
        <template v-if="disk">
          <div>
            <strong>{{ diskSize(disk.free) }} free</strong>
            <span class="muted"> of {{ diskSize(disk.total) }}</span>
          </div>
          <div class="bar" aria-hidden="true">
            <div :style="{ width: share(disk.total - disk.free, disk.total) }" />
          </div>
        </template>
      </div>
      <button
        v-if="trashInfo?.items || emptying"
        class="row"
        :disabled="emptying || moving"
        :aria-busy="emptying"
        @click="askToEmpty"
      >
        <span v-if="emptying" class="spinner" aria-hidden="true" />
        <span v-if="emptying">Emptying…</span>
        <span v-else class="num">Empty {{ words.trash }} · {{ diskSize(trashInfo!.size) }}</span>
      </button>
      <template v-if="scan && !scanning">
        <div class="tabs" role="tablist">
          <button role="tab" :aria-selected="tab === 'map'" @click="tab = 'map'">Map</button>
          <button role="tab" :aria-selected="tab === 'clean'" @click="tab = 'clean'">
            Clean up<span v-if="clearable" class="num"> · {{ diskSize(clearable) }}</span>
          </button>
        </div>
        <button @click="scan = folder = null">New scan</button>
      </template>
    </header>

    <NoticeBar v-if="error" alert @close="error = ''">{{ error }}</NoticeBar>
    <NoticeBar
      v-if="emptied"
      :key="emptied.id"
      :seconds="emptied.left ? undefined : NOTICE_SECONDS"
      @close="emptied = null"
    >
      <div v-if="emptied.size || !emptied.left">
        Deleted {{ diskSize(emptied.size) }} from the {{ words.trash }}.
      </div>
      <div v-if="emptied.left">
        {{ emptied.left }} {{ emptied.left === 1 ? "item" : "items" }} couldn't be deleted. Try
        emptying the {{ words.trash }} in {{ words.files }}.
      </div>
      <template #actions>
        <button v-if="emptied.left" @click="attempt(api.openTrashInFinder)">
          Open in {{ words.files }}
        </button>
      </template>
    </NoticeBar>
    <NoticeBar
      v-if="uninstalling"
      :key="uninstalling.id"
      :seconds="uninstalling.state === 'open' ? undefined : NOTICE_SECONDS"
      @close="uninstalling = null"
    >
      <template v-if="uninstalling.state === 'open'">
        Started the uninstaller for {{ uninstalling.name }}. The map changes when it's done.
      </template>
      <template v-else>
        {{ uninstalling.name }} is uninstalled.
        <template v-if="uninstalling.state === 'left'">It left some files in its folder.</template>
      </template>
    </NoticeBar>
    <!-- Problems stay until dismissed. Good news closes by itself. -->
    <NoticeBar
      v-if="result"
      :key="result.id"
      :seconds="result.failed.length ? undefined : NOTICE_SECONDS"
      @close="result = null"
    >
      <div v-if="summary">{{ summary }}</div>
      <div v-for="f in result.failed.slice(0, 4)" :key="f.id">
        <strong>{{ f.name }}</strong> was not {{ result.undone ? "put back" : "moved" }}.
        {{ f.error }}
      </div>
      <div v-if="result.failed.length > 4" class="muted">
        {{ result.failed.length - 4 }} more were not {{ result.undone ? "put back" : "moved" }}.
      </div>
      <template #actions>
        <button v-if="result.moved.length && !result.undone" :disabled="moving" @click="undo">
          Undo
        </button>
        <button
          v-if="result.undone && result.failed.length"
          @click="attempt(api.openTrashInFinder)"
        >
          Open in {{ words.files }}
        </button>
        <button v-if="result.moved.length && !result.undone" :disabled="moving" @click="openTrash">
          Open {{ words.trash }}
        </button>
        <button
          v-if="result.moved.length && !result.undone && trashInfo?.items"
          class="danger"
          :disabled="moving"
          @click="askToEmpty"
        >
          Empty {{ words.trash }}…
        </button>
      </template>
    </NoticeBar>

    <div v-if="scanning" class="middle" role="status">
      <span class="spinner large" aria-hidden="true" />
      <h1 class="num">{{ diskSize(progress.bytes) }}</h1>
      <p class="muted num">{{ count(progress.files) }} files measured</p>
      <button @click="api.cancelScan()">Stop</button>
    </div>

    <div v-else-if="opening" class="middle" role="status">
      <span class="spinner large" aria-hidden="true" />
      <p class="muted">Opening your last scan…</p>
    </div>

    <div v-else-if="!scan || !folder" class="middle">
      <h1>What's filling your {{ words.computer }}?</h1>
      <p class="muted intro">
        Acre measures your files and draws them as a map. The bigger the box, the more space it
        uses. Scanning only looks. It never changes anything.
      </p>
      <div class="row">
        <button class="primary" :disabled="picking" @click="start({ kind: 'home' })">
          Map my files
        </button>
        <button :disabled="picking" :aria-busy="picking" class="row" @click="startFolder">
          <span v-if="picking" class="spinner" aria-hidden="true" />
          {{ picking ? "Opening…" : "Choose a folder…" }}
        </button>
        <button :disabled="picking" @click="start({ kind: 'disk' })">Whole disk</button>
      </div>
      <p v-if="!isWindows" class="muted intro">
        macOS may ask if Acre can open folders like Documents. Anything you refuse is left off the
        map.
      </p>
    </div>

    <CleanupList
      v-else-if="tab === 'clean'"
      :items="suggestions"
      :busy="moving"
      @reveal="(id) => attempt(() => api.showInFinder(scan!.scan, id))"
      @trash="(chosen) => trash(chosen.map((c) => c.id))"
    />

    <div v-else class="work">
      <div class="left">
        <nav class="row trail" aria-label="Folder">
          <button
            class="plain"
            :disabled="folder.trail.length < 2 && !scan.can_go_back"
            :aria-label="folder.trail.length < 2 ? 'Back to your map' : 'Up one folder'"
            @click="goUp"
          >
            ←
          </button>
          <template v-for="(step, i) in folder.trail" :key="step.id">
            <span v-if="i" class="muted">›</span>
            <button
              class="plain cut"
              :aria-current="i === folder.trail.length - 1 ? 'location' : undefined"
              @click="open(step.id)"
            >
              {{ step.name }}
            </button>
          </template>
          <span class="grow" />
          <span class="muted when">Scanned {{ ago(scan.at, clock) }}</span>
          <button class="plain when" @click="scanAgain">Scan again</button>
        </nav>
        <div class="canvas">
          <TreeMap
            v-if="tiles.length"
            :tiles="tiles"
            :selected="selectedId === null ? null : String(selectedId)"
            :format="diskSize"
            :describe="describe"
            :label="`Map of ${folder.item.name}`"
            @select="select"
            @open="openKey"
          />
          <p v-else class="middle muted">Nothing in here takes up space.</p>
        </div>
        <footer class="row legend">
          <ToneBadge v-for="tone in TONES" :key="tone" :tone="tone" :label="LABELS[tone]" />
          <span class="grow" />
          <span class="muted">Click to select. Double-click to go inside.</span>
        </footer>
      </div>

      <aside>
        <div v-if="current" class="card">
          <h2 class="name">{{ current.name }}</h2>
          <div class="big">{{ diskSize(current.size) }}</div>
          <div class="muted">
            {{ count(current.files) }} {{ current.files === 1 ? "file" : "files" }}, last changed
            {{ ago(current.modified) }}
          </div>
          <ToneBadge :tone="current.safety" :label="toneLabel(current)" />
          <p>{{ current.reason }}</p>
          <p v-if="current.steps" class="steps">{{ current.steps }}</p>
          <div class="row actions">
            <button
              v-if="current.id !== folder.item.id && canOpen(current)"
              @click="open(current.id)"
            >
              Go inside
            </button>
            <button @click="attempt(() => api.showInFinder(scan!.scan, current!.id))">
              Show in {{ words.files }}
            </button>
            <button
              v-if="canTrash(current)"
              class="danger"
              :disabled="moving"
              @click="trash([current.id])"
            >
              {{ current.app ? `Uninstall ${appName(current.name)}` : `Move to ${words.trash}` }}
            </button>
            <button
              v-if="current.uninstall"
              class="danger"
              :disabled="moving"
              @click="askingToUninstall = current"
            >
              Uninstall…
            </button>
            <button v-else-if="isWindows && current.app" @click="attempt(api.openAppList)">
              Open Settings
            </button>
            <button
              v-if="canDelete(current)"
              class="danger"
              :disabled="moving || emptying"
              @click="deleting = current"
            >
              Delete forever…
            </button>
            <button
              v-else-if="current.trashed && current.steps && trashInfo?.items"
              class="danger"
              :disabled="moving || emptying"
              @click="askToEmpty"
            >
              Empty {{ words.trash }}…
            </button>
          </div>
        </div>
        <h3 class="muted">Biggest in {{ folder.item.name }}</h3>
        <ul class="list">
          <li v-for="item in folder.item.children" :key="item.id">
            <button
              class="plain entry"
              :class="{ on: item.id === selectedId }"
              @click="selectedId = item.id"
              @dblclick="canOpen(item) && open(item.id)"
              @keydown.enter="item.id === selectedId && canOpen(item) && open(item.id)"
            >
              <ToneBadge :tone="item.safety" label="" :title="toneLabel(item)" />
              <span class="cut grow">{{ item.name }}</span>
              <span class="num muted">{{ diskSize(item.size) }}</span>
            </button>
          </li>
        </ul>
        <div v-if="scan.locked" class="locked muted">
          {{ count(scan.locked) }} {{ scan.locked === 1 ? "folder was" : "folders were" }} locked by
          {{ words.system }}.
          <button v-if="!isWindows" class="plain" @click="attempt(api.openDiskAccessSettings)">
            Allow Full Disk Access…
          </button>
        </div>
      </aside>
    </div>

    <ConfirmDialog
      v-if="askingToEmpty"
      :title="`Empty the ${words.trash}?`"
      action="Delete forever"
      danger
      @cancel="askingToEmpty = null"
      @confirm="emptyTrash"
    >
      <p>
        This deletes {{ count(askingToEmpty.items) }}
        {{ askingToEmpty.items === 1 ? "item" : "items" }} ({{ diskSize(askingToEmpty.size) }}) for
        good. <strong>You can't undo it.</strong>
      </p>
      <ul>
        <li v-for="item in askingToEmpty.biggest" :key="item.name" class="row">
          <span class="grow">{{ item.name }}</span>
          <span class="num muted">{{ diskSize(item.size) }}</span>
        </li>
      </ul>
      <p v-if="askingToEmpty.items > askingToEmpty.biggest.length" class="muted">
        and {{ count(askingToEmpty.items - askingToEmpty.biggest.length) }} more
      </p>
      <template #extra><button @click="lookInside">Look inside</button></template>
    </ConfirmDialog>

    <ConfirmDialog
      v-if="askingToUninstall"
      :title="`Uninstall ${askingToUninstall.uninstall}?`"
      action="Uninstall"
      danger
      @cancel="askingToUninstall = null"
      @confirm="uninstall"
    >
      <p>
        This starts the app's own uninstaller. Some ask you again first, and some start straight
        away. <strong>You can't undo it.</strong>
      </p>
    </ConfirmDialog>

    <ConfirmDialog
      v-if="deleting"
      :title="`Delete ${deleting.name} forever?`"
      action="Delete forever"
      danger
      @cancel="deleting = null"
      @confirm="deleteForever"
    >
      <p>This frees {{ diskSize(deleting.size) }}. <strong>You can't undo it.</strong></p>
    </ConfirmDialog>
  </section>
</template>

<style scoped src="./view.css"></style>
