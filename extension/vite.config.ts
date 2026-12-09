import { defineConfig } from "vite-plus";

export default defineConfig({
  root: import.meta.dirname,
  base: "./",
  build: {
    outDir: "../dist-extension",
    emptyOutDir: true,
    modulePreload: { polyfill: false },
    rollupOptions: { input: `${import.meta.dirname}/popup.html` },
  },
});
