<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { api, message, type Group, type MemorySnapshot, type Part, type Status } from "../lib/api";
import { duration, memorySize, share } from "../lib/format";
import { isWindows, words } from "../lib/system";
import type { Tile, Tone } from "../lib/treemap";
import ConfirmDialog from "./ConfirmDialog.vue";
import NoticeBar from "./NoticeBar.vue";
import ToneBadge from "./ToneBadge.vue";
import TreeMap from "./TreeMap.vue";

// Amber and grey mean the same as on the storage map. Green is left out: there it
// means "safe to clear", which would be wrong for an app you are using.
const TONE: Record<Status, Tone> = {
  active: "yours",
  quiet: "yours",
  idle: "check",
  protected: "keep",
};
const LABELS: Record<Status, string> = {
  idle: "Looks idle",
  active: "In use",
  quiet: "Open in the background",
  protected: "Needed",
};
const LEGEND: [Tone, string][] = [
  ["check", "Looks idle"],
  ["yours", "Open"],
  ["keep", "Needed"],
];
const PRESSURE = {
  normal: `Your ${words.computer} has enough memory. There's no need to close anything.`,
  warning: "Memory is getting tight. Closing an app that looks idle would help.",
  critical: `Memory is very low. Close something big to speed up your ${words.computer}.`,
};

const snapshot = ref<MemorySnapshot | null>(null);
const inside = ref<string | null>(null);
const selected = ref<string | null>(null);
const error = ref("");
type Ask = { group: Group; part?: Part; force: boolean };
const asking = ref<Ask | null>(null);
/** Asked to close, waiting to see if it does. */
const closing = ref<{ key: string; name: string; since: number; ask: Ask } | null>(null);
const closed = ref("");

const partKey = (p: Part) => `${p.pid}-${p.started}`;
const groups = computed(() => snapshot.value?.groups ?? []);
const openGroup = computed(() => groups.value.find((g) => g.key === inside.value) ?? null);

/** Beyond this many, the parts are specks, so they share one box. */
const MOST_PARTS = 30;
function partTiles(group: Group): Tile[] {
  const tone = (p: Part) => TONE[p.status === "quiet" ? group.status : p.status];
  const parts = group.parts.filter((p) => p.memory > 0);
  const tiles: Tile[] = parts
    .slice(0, MOST_PARTS)
    .map((p) => ({ key: partKey(p), label: p.label, value: p.memory, tone: tone(p) }));
  const rest = parts.slice(MOST_PARTS);
  if (rest.length) {
    tiles.push({
      key: `rest-${group.key}`,
      label: `${rest.length} smaller parts`,
      value: rest.reduce((sum, p) => sum + p.memory, 0),
      tone: TONE[group.status],
    });
  }
  return tiles;
}
const tiles = computed<Tile[]>(() =>
  openGroup.value
    ? partTiles(openGroup.value)
    : groups.value
        .filter((g) => g.memory > 0)
        .map((g) => ({
          key: g.key,
          label: g.name,
          value: g.memory,
          tone: TONE[g.status],
          children: g.parts.length > 1 ? partTiles(g) : undefined,
        })),
);

function lookup(key: string | null): { group: Group; part?: Part } | null {
  if (!key) return null;
  for (const group of groups.value) {
    if (group.key === key || `rest-${group.key}` === key) return { group };
    const part = group.parts.find((p) => partKey(p) === key);
    if (part) return { group, part };
  }
  return null;
}
const current = computed(() => {
  const found = lookup(selected.value);
  if (found) return found;
  return openGroup.value ? { group: openGroup.value } : null;
});

function describe(key: string): string {
  const found = lookup(key);
  if (!found) return "";
  const { group, part } = found;
  return part ? `${group.name}. ${part.detail || part.reason}` : group.reason;
}
function open(key: string) {
  const found = lookup(key);
  if (found && !openGroup.value) {
    inside.value = found.group.key;
    selected.value = null;
  }
}
function back() {
  inside.value = null;
  selected.value = null;
}

async function refresh() {
  try {
    const next = await api.memory();
    if (next) snapshot.value = next;
  } catch (e) {
    error.value = message(e);
    return;
  }
  if (inside.value && !openGroup.value) back();
  if (closing.value && !lookup(closing.value.key)) {
    closed.value = `${closing.value.name} has closed.`;
    closing.value = null;
  }
}
/** Still open after a fair wait: it may be asking about unsaved work, or be stuck. */
const stuck = computed(
  () => closing.value && snapshot.value && Date.now() - closing.value.since > 12_000,
);

async function close() {
  const ask = asking.value;
  asking.value = null;
  if (!ask) return;
  const { group, part, force } = ask;
  error.value = "";
  closed.value = "";
  try {
    if (part) await api.stopProcess(part, force);
    else await api.quitApp(group.key, force);
    closing.value = {
      key: part ? partKey(part) : group.key,
      name: part ? part.label : group.name,
      since: Date.now(),
      ask,
    };
  } catch (e) {
    error.value = message(e);
  }
}

function onKey(event: KeyboardEvent) {
  if (event.key !== "Escape" || asking.value) return;
  if (selected.value) selected.value = null;
  else back();
}

let timer: ReturnType<typeof setInterval>;
onMounted(() => {
  window.addEventListener("keydown", onKey);
  void refresh();
  timer = setInterval(() => void refresh(), 2000);
});
onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKey);
  clearInterval(timer);
});
</script>

<template>
  <section class="memory">
    <p v-if="!snapshot" class="muted">Reading memory…</p>
    <template v-else>
      <header class="row top">
        <div class="used">
          <div>
            <strong>{{ memorySize(snapshot.used) }} used</strong>
            <span class="muted"> of {{ memorySize(snapshot.total) }}</span>
          </div>
          <div class="bar" aria-hidden="true">
            <div :style="{ width: share(snapshot.used, snapshot.total) }" />
          </div>
          <div v-if="snapshot.promised" class="muted">
            With extra on disk: {{ memorySize(snapshot.promised[0]) }} of
            {{ memorySize(snapshot.promised[1]) }}
          </div>
        </div>
        <p class="grow">{{ PRESSURE[snapshot.pressure] }}</p>
      </header>

      <NoticeBar v-if="error" alert @close="error = ''">{{ error }}</NoticeBar>
      <NoticeBar v-if="closing" @close="closing = null">
        <template v-if="stuck">
          {{ closing.name }} is still open. It may be asking you to save something<template
            v-if="isWindows"
            >, or still running near the clock</template
          >.
        </template>
        <template v-else>Asked {{ closing.name }} to close…</template>
        <template #actions>
          <button v-if="stuck" class="danger" @click="asking = { ...closing.ask, force: true }">
            Force it to close…
          </button>
        </template>
      </NoticeBar>
      <NoticeBar v-else-if="closed" :key="closed" :seconds="5" @close="closed = ''">
        {{ closed }}
      </NoticeBar>

      <div class="work">
        <div class="left">
          <nav class="row trail" aria-label="App">
            <button
              class="plain"
              :disabled="!openGroup"
              aria-label="Back to all apps"
              @click="back"
            >
              ←
            </button>
            <button class="plain" :aria-current="openGroup ? undefined : 'location'" @click="back">
              All apps
            </button>
            <template v-if="openGroup">
              <span class="muted">›</span>
              <button class="plain cut" aria-current="location">{{ openGroup.name }}</button>
            </template>
          </nav>
          <div class="canvas">
            <TreeMap
              :tiles="tiles"
              :selected="selected"
              :format="memorySize"
              :describe="describe"
              label="Map of memory use"
              @select="selected = $event"
              @open="open"
            />
          </div>
          <footer class="row legend">
            <ToneBadge v-for="[tone, text] in LEGEND" :key="tone" :tone="tone" :label="text" />
            <span class="grow" />
            <span class="muted">Click to select. Double-click to go inside.</span>
          </footer>
        </div>

        <aside>
          <div v-if="current" class="card">
            <h2 class="name">{{ current.part ? current.part.label : current.group.name }}</h2>
            <div v-if="current.part" class="muted">Part of {{ current.group.name }}</div>
            <div class="big">{{ memorySize((current.part ?? current.group).memory) }}</div>
            <div v-if="!current.part" class="muted">
              {{ current.group.parts.length }}
              {{ current.group.parts.length === 1 ? "process" : "processes" }}
            </div>
            <ToneBadge
              :tone="TONE[(current.part ?? current.group).status]"
              :label="LABELS[(current.part ?? current.group).status]"
            />
            <p>{{ (current.part ?? current.group).reason }}</p>
            <p v-if="current.part?.detail" class="muted name">{{ current.part.detail }}</p>
            <div class="row actions">
              <button
                v-if="!current.part && !openGroup && current.group.parts.length > 1"
                @click="open(current.group.key)"
              >
                Go inside
              </button>
              <button
                v-if="current.part?.can_stop"
                class="danger"
                @click="asking = { ...current, force: false }"
              >
                Stop this…
              </button>
              <button
                v-else-if="current.group.can_quit"
                class="danger"
                @click="asking = { group: current.group, force: false }"
              >
                Quit {{ current.group.name }}…
              </button>
              <button
                v-else-if="current.group.can_force"
                class="danger"
                @click="asking = { group: current.group, force: true }"
              >
                Force to close…
              </button>
            </div>
          </div>
          <div v-else class="card">
            <h2>What's using your memory?</h2>
            <p>Select a box to see what it is and whether you can close it.</p>
            <p class="muted">
              Acre has been watching for {{ duration(snapshot.watching_for) }}. It needs at least 30
              minutes to say an app looks idle.
            </p>
          </div>
          <h3 class="muted">{{ openGroup ? `Biggest in ${openGroup.name}` : "Biggest apps" }}</h3>
          <ul class="list">
            <template v-if="openGroup">
              <li v-for="p in openGroup.parts" :key="partKey(p)">
                <button
                  class="plain entry"
                  :class="{ on: partKey(p) === selected }"
                  @click="selected = partKey(p)"
                >
                  <ToneBadge :tone="TONE[p.status]" label="" :title="LABELS[p.status]" />
                  <span class="cut grow">{{ p.label }}</span>
                  <span class="num muted">{{ memorySize(p.memory) }}</span>
                </button>
              </li>
            </template>
            <template v-else>
              <li v-for="g in groups" :key="g.key">
                <button
                  class="plain entry"
                  :class="{ on: g.key === selected }"
                  @click="selected = g.key"
                  @dblclick="open(g.key)"
                  @keydown.enter="g.key === selected && open(g.key)"
                >
                  <ToneBadge :tone="TONE[g.status]" label="" :title="LABELS[g.status]" />
                  <span class="cut grow">{{ g.name }}</span>
                  <span class="num muted">{{ memorySize(g.memory) }}</span>
                </button>
              </li>
            </template>
          </ul>
          <p v-if="isWindows" class="muted">
            The boxes include memory that Windows has squeezed or moved to your disk, so they can
            add up to more than {{ memorySize(snapshot.total) }}.
          </p>
          <p v-else class="muted">
            macOS hides some of its own memory, so the boxes add up to less than the total.
          </p>
        </aside>
      </div>
    </template>

    <ConfirmDialog
      v-if="asking"
      :title="`${asking.force ? 'Force' : asking.part ? 'Stop' : 'Quit'} ${
        asking.part ? asking.part.label : asking.group.name
      }${asking.force ? ' to close' : ''}?`"
      :action="asking.force ? 'Force to close' : asking.part ? 'Stop' : 'Quit'"
      :danger="asking.force"
      @cancel="asking = null"
      @confirm="close"
    >
      <p v-if="asking.force">Anything you haven't saved in it will be lost.</p>
      <p v-else-if="asking.part">
        {{ asking.part.reason }} Whatever depends on it will stop working until you start it again.
        <template v-if="isWindows">It stops straight away, without saving anything.</template>
      </p>
      <p v-else>
        {{ isWindows ? "This closes its windows" : "It quits the normal way" }}, so it can ask you
        to save your work first.
      </p>
      <p v-if="asking.part?.detail" class="muted name">{{ asking.part.detail }}</p>
    </ConfirmDialog>
  </section>
</template>

<style scoped src="./view.css"></style>
