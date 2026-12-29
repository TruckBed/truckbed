import babel from "@rolldown/plugin-babel";
import react, { reactCompilerPreset } from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import { thirdPartyNotices } from "./scripts/third-party-notices";

const apiProxy = process.env.TRUCKBED_API_PROXY ?? "http://127.0.0.1:8420";

export default defineConfig({
  plugins: [
    react(),
    // React Compiler (stable Babel build): automatic memoization, so components don't
    // re-render needlessly on weak TV CPUs.
    babel({ presets: [reactCompilerPreset()] }),
    thirdPartyNotices(),
  ],
  resolve: {
    // `@/components`, `@/api`… (DESIGN.md §6, §18).
    alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) },
  },
  css: {
    // CSS Modules and the token file go through Lightning CSS, which lowers nesting and other
    // newer syntax for Vite's default browsers, the ones the JS is built for.
    transformer: "lightningcss",
  },
  build: {
    cssMinify: "lightningcss",
    sourcemap: true,
    // dist/.vite/manifest.json: scripts/check-budget.mjs uses it to tell the initial
    // (entry + static imports) JS apart from lazily loaded chunks.
    manifest: true,
  },
  server: {
    proxy: {
      "/api": apiProxy,
      "/health": apiProxy,
    },
  },
});
