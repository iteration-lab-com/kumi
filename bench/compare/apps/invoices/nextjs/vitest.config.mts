import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// The `@/…` imports of tsconfig.json, written out: `tsconfigPaths` reads every tsconfig it can
// find above this folder too, and fails when the app sits inside another repository.
export default defineConfig({
  plugins: [react()],
  resolve: { alias: { "@": fileURLToPath(new URL(".", import.meta.url)).replace(/\/$/, "") } },
  test: {
    environment: "node",
  },
});
