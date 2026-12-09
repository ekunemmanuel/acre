<script setup lang="ts">
import { computed, ref, watch } from "vue";
import type { Suggestion } from "../lib/api";
import { ago, diskSize } from "../lib/format";
import { words } from "../lib/system";
import ToneBadge from "./ToneBadge.vue";

const props = defineProps<{ items: Suggestion[]; busy: boolean }>();
const emit = defineEmits<{ trash: [items: Suggestion[]]; reveal: [id: number] }>();

const chosen = ref(new Set<number>());
watch(
  () => props.items,
  (items) => {
    const still = new Set(items.map((i) => i.id));
    chosen.value = new Set([...chosen.value].filter((id) => still.has(id)));
  },
);

const sum = (items: Suggestion[]) => items.reduce((total, i) => total + i.size, 0);
const groups = computed(() => [
  {
    tone: "safe" as const,
    title: "Safe to clear",
    note: `Your ${words.computer} or your tools can make these again.`,
    items: props.items.filter((i) => i.safety === "safe"),
  },
  {
    tone: "check" as const,
    title: "Check first",
    note: "Probably clutter, but only you know.",
    items: props.items.filter((i) => i.safety === "check"),
  },
  {
    tone: "elsewhere" as const,
    title: "Remove another way",
    note: "Acre can't clear these safely, but you can. Here's how.",
    items: props.items.filter((i) => i.safety === "elsewhere"),
  },
]);
const picked = computed(() => props.items.filter((i) => chosen.value.has(i.id)));

function toggle(ids: number[], on: boolean) {
  const next = new Set(chosen.value);
  for (const id of ids) {
    if (on) next.add(id);
    else next.delete(id);
  }
  chosen.value = next;
}
</script>

<template>
  <div class="cleanup">
    <div class="scroll">
      <p v-if="!items.length" class="muted">No clutter found here.</p>
      <template v-for="group in groups" :key="group.tone">
        <section v-if="group.items.length">
          <header class="row">
            <div class="grow">
              <h2><ToneBadge :tone="group.tone" :label="group.title" /></h2>
              <p class="muted">{{ group.note }}</p>
            </div>
            <strong class="num">{{ diskSize(sum(group.items)) }}</strong>
            <!-- "Check first" has no select-all on purpose. -->
            <button
              v-if="group.tone === 'safe'"
              @click="
                toggle(
                  group.items.map((i) => i.id),
                  !group.items.every((i) => chosen.has(i.id)),
                )
              "
            >
              {{ group.items.every((i) => chosen.has(i.id)) ? "Select none" : "Select all" }}
            </button>
          </header>
          <ul>
            <li v-for="item in group.items" :key="item.id" class="row">
              <component :is="item.steps ? 'div' : 'label'" class="row grow entry">
                <input
                  v-if="!item.steps"
                  type="checkbox"
                  :checked="chosen.has(item.id)"
                  @change="toggle([item.id], ($event.target as HTMLInputElement).checked)"
                />
                <span class="grow">
                  <span class="cut line"
                    ><strong>{{ item.name }}</strong>
                    <span class="muted"> in {{ item.folder }}</span></span
                  >
                  <span v-if="item.steps" class="line muted"
                    >{{ item.reason }} {{ item.steps }}</span
                  >
                  <span v-else class="cut line muted"
                    >{{ item.reason }} Last changed {{ ago(item.modified) }}.</span
                  >
                </span>
              </component>
              <span class="num">{{ diskSize(item.size) }}</span>
              <button class="plain" @click="emit('reveal', item.id)">Show</button>
            </li>
          </ul>
        </section>
      </template>
    </div>
    <footer class="row">
      <span class="grow">
        <template v-if="picked.length"
          >{{ picked.length }} selected, <strong>{{ diskSize(sum(picked)) }}</strong></template
        >
        <span v-else class="muted">Select what you want to clear.</span>
      </span>
      <button class="primary" :disabled="!picked.length || busy" @click="emit('trash', picked)">
        {{ busy ? "Moving…" : `Move to ${words.trash}` }}
      </button>
    </footer>
  </div>
</template>

<style scoped>
.cleanup {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
}
section {
  margin-bottom: 22px;
}
section header {
  gap: 14px;
  padding: 8px 10px;
}
li {
  gap: 14px;
  padding: 7px 10px;
  border-top: 1px solid var(--line);
}
.entry {
  gap: 12px;
}
.line {
  display: block;
}
footer {
  padding-top: 12px;
  border-top: 1px solid var(--line);
}
</style>
