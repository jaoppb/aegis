// The dashboard's build: Preact JSX through Vite's own oxc transform (no Babel, no preset, #349),
// Tailwind as a Vite plugin, and Vitest on happy-dom.
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vitest/config";

export default defineConfig({
  build: {
    // The controller serves dist/ (embedded in its binary): the shell's CSP allows no inline script or style.
    assetsInlineLimit: 0,
  },
  oxc: {
    jsx: {
      importSource: "preact",
      runtime: "automatic",
    },
  },
  plugins: [tailwindcss()],
  test: {
    environment: "happy-dom",
    // Testing Library cleans up after each test through the globals (afterEach trips noTestHooks).
    globals: true,
    include: ["src/**/*.test.{ts,tsx}", "scripts/**/*.test.ts"],
  },
});
