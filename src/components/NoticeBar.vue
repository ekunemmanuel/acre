<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";

/** With `seconds`, closes by itself. Without, it stays until dismissed. */
const props = defineProps<{ seconds?: number; alert?: boolean }>();
const emit = defineEmits<{ close: [] }>();

const STEP = 50;
const left = ref((props.seconds ?? 0) * 1000);
const share = computed(() => left.value / ((props.seconds ?? 1) * 1000));
const pointed = ref(false);
const focused = ref(false);

let timer: ReturnType<typeof setInterval> | undefined;
let last = 0;
onMounted(() => {
  if (!props.seconds) return;
  last = performance.now();
  timer = setInterval(() => {
    const now = performance.now();
    // Waits while someone is reading it or reaching for a button.
    if (!pointed.value && !focused.value) left.value -= now - last;
    last = now;
    if (left.value <= 0) {
      clearInterval(timer);
      emit("close");
    }
  }, STEP);
});
onBeforeUnmount(() => clearInterval(timer));
</script>

<template>
  <div
    class="notice"
    :role="alert ? 'alert' : 'status'"
    @mouseenter="pointed = true"
    @mouseleave="pointed = false"
    @focusin="focused = true"
    @focusout="focused = false"
  >
    <div class="grow"><slot /></div>
    <slot name="actions" />
    <button class="plain" @click="emit('close')">Dismiss</button>
    <div
      v-if="seconds"
      class="left"
      :style="{ transform: `scaleX(${share})` }"
      aria-hidden="true"
    />
  </div>
</template>

<style scoped>
.notice {
  position: relative;
  overflow: hidden;
}
.left {
  position: absolute;
  left: 0;
  right: 0;
  bottom: 0;
  height: 2px;
  background: var(--button);
  transform-origin: left;
}
</style>
