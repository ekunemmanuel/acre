import vue from "@vitejs/plugin-vue";
import { defineConfig, lazyPlugins } from "vite-plus";

export default defineConfig({
  base: "./",
  clearScreen: false,
  server: {
    port: 5210,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
  fmt: { ignorePatterns: ["src-tauri/**", "dist-extension/**"] },
  lint: {
    ignorePatterns: ["src-tauri/**", "dist/**", "dist-extension/**"],
    jsPlugins: [{ name: "vite-plus", specifier: "vite-plus/oxlint-plugin" }],
    rules: { "vite-plus/prefer-vite-plus-imports": "error" },
    options: { typeAware: true, typeCheck: true },
  },
  test: { include: ["src/**/*.test.ts", "extension/**/*.test.ts"] },
  plugins: lazyPlugins(() => [vue()]),
});
