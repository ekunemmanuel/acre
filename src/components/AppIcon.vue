<script setup lang="ts">
defineProps<{ name: "drive" | "ram" | "theme" | "sidebar" }>();
</script>

<template>
  <svg
    viewBox="0 0 24 24"
    width="18"
    height="18"
    fill="none"
    stroke="currentColor"
    stroke-width="1.7"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <template v-if="name === 'drive'">
      <path
        d="M5.6 5.2 2.5 12.5V18a2 2 0 0 0 2 2h15a2 2 0 0 0 2-2v-5.5l-3.1-7.3A2 2 0 0 0 16.6 4H7.4a2 2 0 0 0-1.8 1.2Z"
      />
      <path d="M2.5 12.5h19M6.5 16.3h.01M10 16.3h.01" />
    </template>
    <template v-else-if="name === 'ram'">
      <path d="M3.5 6h17A1.5 1.5 0 0 1 22 7.5V16H2V7.5A1.5 1.5 0 0 1 3.5 6Z" />
      <path d="M6 9.2h2.4v3.4H6zM10.8 9.2h2.4v3.4h-2.4zM15.6 9.2H18v3.4h-2.4z" />
      <path d="M4.5 16v3M8.3 16v3M15.7 16v3M19.5 16v3" />
    </template>
    <template v-else-if="name === 'theme'">
      <circle cx="12" cy="12" r="9" />
      <path d="M12 3a9 9 0 0 1 0 18Z" fill="currentColor" />
    </template>
    <template v-else>
      <rect x="3" y="4" width="18" height="16" rx="2.5" />
      <path d="M9.5 4v16" />
    </template>
  </svg>
</template>

<style scoped>
svg {
  flex: none;
  display: block;
}
</style>
