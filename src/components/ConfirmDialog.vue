<script setup lang="ts">
import { onMounted, useTemplateRef } from "vue";

defineProps<{ title: string; action: string; danger?: boolean }>();
const emit = defineEmits<{ confirm: []; cancel: [] }>();
const dialog = useTemplateRef("dialog");
onMounted(() => dialog.value!.showModal());
</script>

<template>
  <dialog ref="dialog" aria-labelledby="confirm-title" @cancel.prevent="emit('cancel')">
    <h2 id="confirm-title">{{ title }}</h2>
    <div class="body"><slot /></div>
    <div class="row actions">
      <slot name="extra" />
      <span class="grow" />
      <button autofocus @click="emit('cancel')">Cancel</button>
      <button :class="danger ? 'danger' : 'primary'" @click="emit('confirm')">{{ action }}</button>
    </div>
  </dialog>
</template>

<style scoped>
dialog[open] {
  display: flex;
  flex-direction: column;
}
dialog {
  width: 440px;
  max-height: calc(100vh - 80px);
  padding: 20px;
  overflow: hidden;
  overflow-wrap: anywhere;
  border: 1px solid var(--line);
  border-radius: 12px;
  background: var(--raised);
  color: var(--ink);
  box-shadow: var(--shadow);
}
dialog::backdrop {
  background: rgb(0 0 0 / 0.4);
}
/* Only this part scrolls, so the buttons are always in reach. */
.body {
  min-height: 0;
  overflow-y: auto;
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 10px;
  margin: 10px 0 18px;
}
.actions {
  flex: none;
}
</style>
