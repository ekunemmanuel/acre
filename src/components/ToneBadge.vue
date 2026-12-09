<script setup lang="ts">
import type { Tone } from "../lib/treemap";

defineProps<{ tone: Tone; label: string }>();

// A shape as well as a colour, so the meaning never depends on colour alone.
const shapes: Record<Tone, string> = {
  yours: "M8 3.2a4.8 4.8 0 1 0 0 9.6a4.8 4.8 0 1 0 0-9.6z",
  safe: "M6.6 12.6 2.6 8.6l1.7-1.7 2.3 2.3 5.1-5.2 1.7 1.7z",
  check: "M8 2 15 14H1z",
  elsewhere: "M2.5 6.4h6V3l5.5 5-5.5 5V9.6h-6z",
  keep: "M4.5 7V5.2a3.5 3.5 0 0 1 7 0V7H13v7H3V7zm1.8 0h3.4V5.2a1.7 1.7 0 0 0-3.4 0z",
};
</script>

<template>
  <span class="badge">
    <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true">
      <path :d="shapes[tone]" :fill="tone === 'keep' ? 'var(--ink-2)' : `var(--${tone})`" />
    </svg>
    <span>{{ label }}</span>
  </span>
</template>

<style scoped>
.badge {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  white-space: nowrap;
}
</style>
