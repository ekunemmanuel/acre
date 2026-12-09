<script setup lang="ts">
import { theme, THEMES, type Theme } from "../lib/theme";
import AppIcon from "./AppIcon.vue";

const LABELS: Record<Theme, string> = { auto: "Auto", light: "Light", dark: "Dark" };
</script>

<template>
  <!-- The real menu lies invisibly over the icon and text, so the system draws the list itself. -->
  <div class="menu" :title="`Theme: ${LABELS[theme]}`">
    <AppIcon name="theme" />
    <span class="name text">{{ LABELS[theme] }}</span>
    <svg class="text" viewBox="0 0 10 6" width="10" height="6" aria-hidden="true">
      <path d="m1 1 4 4 4-4" fill="none" stroke="currentColor" stroke-width="1.6" />
    </svg>
    <select v-model="theme" aria-label="Theme">
      <option v-for="option in THEMES" :key="option" :value="option">{{ LABELS[option] }}</option>
    </select>
  </div>
</template>

<style scoped>
.menu {
  position: relative;
  display: flex;
  align-items: center;
  gap: 9px;
  height: 34px;
  padding: 0 8px;
  overflow: hidden;
  border: 1px solid transparent;
  border-radius: 7px;
}
.menu:hover {
  border-color: var(--ink-2);
}
.menu:focus-within:has(:focus-visible) {
  outline: 2px solid var(--yours);
  outline-offset: 2px;
}
.name {
  flex: 1;
}
select {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  margin: 0;
  opacity: 0;
  font: inherit;
}
</style>
