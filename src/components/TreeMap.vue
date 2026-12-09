<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, useTemplateRef } from "vue";
import { layout, type Box, type Tile } from "../lib/treemap";

const props = defineProps<{
  tiles: Tile[];
  selected: string | null;
  format: (value: number) => string;
  describe: (key: string) => string;
  label: string;
}>();
const emit = defineEmits<{ select: [key: string]; open: [key: string] }>();

const frame = useTemplateRef("frame");
const size = ref({ w: 0, h: 0 });
const hover = ref<{ box: Box; x: number; y: number } | null>(null);

let observer: ResizeObserver | undefined;
onMounted(() => {
  observer = new ResizeObserver(([entry]) => {
    if (entry) size.value = { w: entry.contentRect.width, h: entry.contentRect.height };
  });
  observer.observe(frame.value!);
});
onBeforeUnmount(() => observer?.disconnect());

const boxes = computed(() => layout(props.tiles, { x: 0, y: 0, w: size.value.w, h: size.value.h }));
const byKey = computed(() => new Map(boxes.value.map((box) => [box.tile.key, box])));

// One listener for the whole map instead of several on each of hundreds of boxes.
function boxAt(event: Event): Box | undefined {
  const element = (event.target as HTMLElement).closest<HTMLElement>("[data-key]");
  return element ? byKey.value.get(element.dataset.key!) : undefined;
}
function onMove(event: MouseEvent) {
  const box = boxAt(event);
  if (!box) {
    hover.value = null;
    return;
  }
  const area = frame.value!.getBoundingClientRect();
  hover.value = { box, x: event.clientX - area.left, y: event.clientY - area.top };
}
function onClick(event: MouseEvent) {
  const box = boxAt(event);
  if (box) emit("select", box.tile.key);
}
function onDoubleClick(event: MouseEvent) {
  const box = boxAt(event);
  if (box) emit("open", box.tile.key);
}

const tip = computed(() => {
  if (!hover.value) return null;
  const { x, y, box } = hover.value;
  // Flips to the other side of the pointer near the edges.
  return {
    title: box.tile.label,
    value: props.format(box.tile.value),
    note: props.describe(box.tile.key),
    style: {
      left: x > size.value.w - 280 ? "auto" : `${x + 14}px`,
      right: x > size.value.w - 280 ? `${size.value.w - x + 14}px` : "auto",
      top: y > size.value.h - 100 ? "auto" : `${y + 14}px`,
      bottom: y > size.value.h - 100 ? `${size.value.h - y + 14}px` : "auto",
    },
  };
});
</script>

<template>
  <div
    ref="frame"
    class="map"
    role="img"
    :aria-label="`${label}. The same items are in the list beside it.`"
    @mousemove="onMove"
    @mouseleave="hover = null"
    @click="onClick"
    @dblclick="onDoubleClick"
  >
    <div
      v-for="box in boxes"
      :key="box.tile.key"
      :data-key="box.tile.key"
      class="box"
      :class="[box.tile.tone, { framed: box.framed, selected: box.tile.key === selected }]"
      :style="{
        transform: `translate(${box.x}px, ${box.y}px)`,
        width: `${box.w}px`,
        height: `${box.h}px`,
      }"
    >
      <div v-if="box.framed" class="title">
        <span class="cut">{{ box.tile.label }}</span>
        <span v-if="box.w > 130" class="num size">{{ format(box.tile.value) }}</span>
      </div>
      <div v-else-if="box.w > 52 && box.h > 22" class="label">
        <div class="cut">{{ box.tile.label }}</div>
        <div v-if="box.h > 40" class="num size">{{ format(box.tile.value) }}</div>
      </div>
    </div>
    <div v-if="tip" class="tip" :style="tip.style">
      <strong>{{ tip.title }}</strong>
      <div class="num">{{ tip.value }}</div>
      <div class="muted">{{ tip.note }}</div>
    </div>
  </div>
</template>

<style scoped>
.map {
  position: relative;
  width: 100%;
  height: 100%;
  overflow: hidden;
}
.box {
  position: absolute;
  top: 0;
  left: 0;
  overflow: hidden;
  border-radius: 3px;
  font-size: 11.5px;
  line-height: 1.35;
}
.yours {
  --fill: var(--yours);
  --on: var(--yours-ink);
}
.safe {
  --fill: var(--safe);
  --on: var(--safe-ink);
}
.check {
  --fill: var(--check);
  --on: var(--check-ink);
}
.elsewhere {
  --fill: var(--elsewhere);
  --on: var(--elsewhere-ink);
}
.keep {
  --fill: var(--keep);
  --on: var(--keep-ink);
}
.box {
  background: var(--fill);
  color: var(--on);
}
.framed {
  background: color-mix(in srgb, var(--fill) var(--frame), var(--surface));
  color: var(--ink);
}
/* Padding on the box itself would make the tiniest boxes wider than their share. */
.label {
  padding: 3px 6px;
}
.title {
  display: flex;
  gap: 6px;
  justify-content: space-between;
  padding: 2px 6px;
  font-weight: 600;
}
.size {
  opacity: 0.85;
  font-weight: 400;
}
.box:hover {
  filter: brightness(1.12);
}
.box.framed:hover {
  filter: none;
}
.selected {
  box-shadow:
    inset 0 0 0 2px var(--ink),
    inset 0 0 0 3px var(--surface);
}
.tip {
  position: absolute;
  z-index: 2;
  max-width: 260px;
  padding: 8px 10px;
  border: 1px solid var(--line);
  border-radius: 8px;
  background: var(--raised);
  box-shadow: var(--shadow);
  pointer-events: none;
  overflow-wrap: anywhere;
}
</style>
