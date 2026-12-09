<script setup lang="ts">
import { ref, watch } from "vue";
import AppIcon from "./AppIcon.vue";
import ThemeMenu from "./ThemeMenu.vue";

const view = defineModel<"storage" | "memory">({ required: true });

const VIEWS = [
  { id: "storage", label: "Storage", icon: "drive" },
  { id: "memory", label: "Memory", icon: "ram" },
] as const;

const KEY = "sidebar";
const small = ref(localStorage.getItem(KEY) === "small");
watch(small, (now) => localStorage.setItem(KEY, now ? "small" : "full"));
</script>

<template>
  <nav aria-label="Main" :class="{ small }">
    <div class="head">
      <button
        class="item toggle"
        :aria-label="small ? 'Expand sidebar' : 'Shrink sidebar'"
        :aria-expanded="!small"
        :title="small ? 'Expand sidebar' : 'Shrink sidebar'"
        @click="small = !small"
      >
        <AppIcon name="sidebar" />
      </button>
      <strong class="text" :aria-hidden="small">Acre</strong>
    </div>
    <button
      v-for="v in VIEWS"
      :key="v.id"
      class="item"
      :aria-label="v.label"
      :aria-current="view === v.id ? 'page' : undefined"
      :title="small ? v.label : undefined"
      @click="view = v.id"
    >
      <AppIcon :name="v.icon" />
      <span class="text">{{ v.label }}</span>
    </button>
    <ThemeMenu class="theme" />
    <!-- The same as the button above, for people who reach for the edge. -->
    <div class="edge" aria-hidden="true" @click="small = !small" />
  </nav>
</template>

<style scoped>
nav {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 4px;
  width: 148px;
  padding: 12px 10px;
  border-right: 1px solid var(--line);
  white-space: nowrap;
  transition: width 0.22s cubic-bezier(0.3, 0, 0.2, 1);
}
/* The text stays in the page and slides under the icon, so it animates both ways. */
nav :deep(.text) {
  transition:
    opacity 0.16s ease-out 0.06s,
    transform 0.22s cubic-bezier(0.3, 0, 0.2, 1);
}
nav.small :deep(.text) {
  opacity: 0;
  transform: translateX(-10px);
  transition-delay: 0s;
}
nav.small {
  width: 57px;
}
.item {
  display: flex;
  align-items: center;
  gap: 9px;
  height: 34px;
  padding: 0 8px;
  overflow: hidden;
  border-color: transparent;
  background: none;
}
.head {
  overflow: hidden;
  display: flex;
  align-items: center;
  margin-bottom: 6px;
}
.head strong {
  font-size: 16px;
}
.toggle {
  flex: none;
  outline-offset: -2px;
  color: var(--ink-2);
}
.item[aria-current] {
  background: var(--raised);
  border-color: var(--line);
  font-weight: 600;
}
.theme {
  margin-top: auto;
}
.edge {
  position: absolute;
  z-index: 1;
  top: 0;
  right: -5px;
  bottom: 0;
  width: 9px;
  cursor: col-resize;
}
.edge:hover {
  background: linear-gradient(
    to right,
    transparent 3px,
    var(--ink-2) 3px,
    var(--ink-2) 5px,
    transparent 5px
  );
}
</style>
