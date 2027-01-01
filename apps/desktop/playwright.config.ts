import { defineConfig } from "@playwright/test";

// The real app with its real window, not a browser: `npm run app` builds it first.
export default defineConfig({
  testDir: "e2e",
  timeout: 60_000,
  // The computers of the CI are slow at times. Where time matters, the test says so.
  expect: { timeout: 20_000 },
  workers: 2,
  forbidOnly: !!process.env.CI,
  reporter: "list",
});
