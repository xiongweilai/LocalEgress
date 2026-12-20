import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Tauri serves the built assets from the binary itself, so relative asset paths are required.
export default defineConfig({
  plugins: [react()],
  base: "./",
  build: {
    outDir: "dist",
    emptyOutDir: true,
    target: "chrome110",
    sourcemap: false,
  },
  server: {
    port: 5173,
    strictPort: true,
  },
});
