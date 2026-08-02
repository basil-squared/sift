import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: {
      // `target` is at the workspace root, not under src-tauri, so the stock
      // Tauri ignore pattern misses it. Watching it is fatal on Windows:
      // cargo holds locks on the .exe files it's writing and the watcher dies
      // with EBUSY, taking the whole dev command with it.
      ignored: ["**/target/**", "**/src-tauri/**"],
    },
  },
});
