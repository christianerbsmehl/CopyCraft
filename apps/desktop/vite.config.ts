import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  // Licence texts of the bundled packages, for the release archives.
  build: { license: { fileName: "licenses.md" } },
  server: { port: 5173, strictPort: true, watch: { ignored: ["**/src-tauri/**"] } },
});
