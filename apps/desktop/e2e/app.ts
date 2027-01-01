import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { copyFileSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

import { chromium, test as base, type Page } from "@playwright/test";

const target = process.env.CARGO_TARGET_DIR ?? resolve(import.meta.dirname, "../../../target");
const program = process.env.COPYCRAFT_APP ?? join(target, "debug", "copycraft-app.exe");

export interface App {
  page: Page;
  /** Folder of this test, gone afterwards. */
  folder: string;
  process: ChildProcess;
  /** Ends the app like a power cut and starts it again. */
  restart: () => Promise<void>;
}

async function start(folder: string, file: string) {
  // The browser chooses a free port and writes it down. In the CI a policy of Windows says the same,
  // because WebView2 ignores the variable there.
  const active = join(folder, "webview", "EBWebView", "DevToolsActivePort");
  rmSync(active, { force: true });
  const child = spawn(program, ["--simulate", file], {
    env: {
      ...process.env,
      LOCALAPPDATA: folder,
      WEBVIEW2_USER_DATA_FOLDER: join(folder, "webview"),
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: "--remote-debugging-port=0 --lang=en-US",
    },
  });
  const ended = new Promise((done) => child.once("exit", done));
  const connect = async () => {
    for (let tries = 0; ; tries++) {
      try {
        const port = readFileSync(active, "utf8").split("\n")[0];
        return await chromium.connectOverCDP(`http://127.0.0.1:${port}`);
      } catch (error) {
        if (tries > 60 || child.exitCode !== null) throw error;
        await new Promise((done) => setTimeout(done, 250));
      }
    }
  };
  try {
    const browser = await connect();
    const context = browser.contexts()[0]!;
    const page = context.pages()[0] ?? (await context.waitForEvent("page"));
    // The window may still be on its way from the empty page to ours.
    await page.getByRole("heading", { name: "CopyCraft" }).waitFor();
    return { child, ended, browser, page };
  } catch (error) {
    child.kill();
    await ended;
    throw error;
  }
}

/** Starts the app with a simulated disc. The drives of the computer stay untouched. */
export const test = base.extend<{ disc: string; answer: string; front: string; app: App }>({
  disc: ["", { option: true }],
  /** What MusicBrainz would say about the disc. */
  answer: ["", { option: true }],
  /** File with the picture that every edition has. */
  front: ["", { option: true }],
  app: async ({ disc, answer, front }, use) => {
    if (!existsSync(program)) throw new Error(`${program} is missing: npm run app`);
    const folder = mkdtempSync(join(tmpdir(), "copycraft-e2e-"));
    const file = join(folder, "cd.toml");
    writeFileSync(file, disc);
    if (answer) writeFileSync(join(folder, "cd.musicbrainz.json"), answer);
    if (front) copyFileSync(front, join(folder, "cd.cover.png"));
    let running: Awaited<ReturnType<typeof start>> | undefined;
    try {
      running = await start(folder, file);
      const app: App = {
        page: running.page,
        folder,
        process: running.child,
        restart: async () => {
          const { browser, child, ended } = running!;
          // With the processes of the web view.
          execFileSync("taskkill", ["/PID", String(child.pid), "/T", "/F"]);
          await ended;
          await browser.close().catch(() => undefined);
          running = await start(folder, file);
          app.page = running.page;
          app.process = running.child;
        },
      };
      await use(app);
      await running.browser.close().catch(() => undefined);
    } finally {
      running?.child.kill();
      await running?.ended;
      // The web view lets go of its files a little later.
      rmSync(folder, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
    }
  },
});

export { expect } from "@playwright/test";
