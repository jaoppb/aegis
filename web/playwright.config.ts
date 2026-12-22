// The layout tests of `just web-layout-check` (#380): the built dashboard in Chromium, at the widths
// of a phone, a tablet and a desktop. happy-dom has no layout, so Vitest cannot see an overflow.
import { defineConfig } from "@playwright/test";

const origin = "http://localhost:4173";
const height = 900;

export default defineConfig({
  forbidOnly: true,
  projects: [
    { name: "mobile", use: { viewport: { height, width: 390 } } },
    { name: "tablet", use: { viewport: { height, width: 768 } } },
    { name: "desktop", use: { viewport: { height, width: 1440 } } },
  ],
  testDir: "layout",
  use: { baseURL: origin, permissions: ["clipboard-read", "clipboard-write"] },
  webServer: {
    command: "pnpm build && pnpm exec vite preview --port 4173 --strictPort",
    url: origin,
  },
});
