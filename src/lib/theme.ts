import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ref, watchEffect } from "vue";

export const THEMES = ["auto", "light", "dark"] as const;
export type Theme = (typeof THEMES)[number];

const KEY = "theme";
export const isTheme = (value: unknown): value is Theme => THEMES.includes(value as Theme);

export const resolve = (theme: Theme, systemIsDark: boolean): "light" | "dark" =>
  theme === "auto" ? (systemIsDark ? "dark" : "light") : theme;

export const theme = ref<Theme>("auto");

/** Call before anything is drawn, so the window never flashes the wrong colours. */
export function startTheme() {
  const saved = localStorage.getItem(KEY);
  if (isTheme(saved)) theme.value = saved;

  const system = window.matchMedia("(prefers-color-scheme: dark)");
  const systemIsDark = ref(system.matches);
  system.addEventListener("change", (event) => (systemIsDark.value = event.matches));

  watchEffect(() => {
    document.documentElement.dataset.theme = resolve(theme.value, systemIsDark.value);
  });
  watchEffect(() => {
    localStorage.setItem(KEY, theme.value);
    // The title bar and system dialogs belong to the system, so it has to be told too.
    if (isTauri()) {
      getCurrentWindow()
        .setTheme(theme.value === "auto" ? null : theme.value)
        .catch((e: unknown) => console.error("Couldn't change the title bar", e));
    }
  });
}
