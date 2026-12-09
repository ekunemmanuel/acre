<script setup lang="ts">
import { ref } from "vue";
import MemoryView from "./components/MemoryView.vue";
import SideBar from "./components/SideBar.vue";
import StorageView from "./components/StorageView.vue";

const view = ref<"storage" | "memory">("storage");
</script>

<template>
  <div class="app">
    <SideBar v-model="view" />
    <main>
      <StorageView v-show="view === 'storage'" />
      <MemoryView v-if="view === 'memory'" />
    </main>
  </div>
</template>

<style scoped>
.app {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  height: 100%;
}
main {
  min-width: 0;
  min-height: 0;
  height: 100vh;
  background: var(--surface);
}
</style>
