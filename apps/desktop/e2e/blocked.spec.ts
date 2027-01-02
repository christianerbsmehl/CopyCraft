import { execFileSync } from "node:child_process";
import { createServer } from "node:net";

import { AxeBuilder } from "@axe-core/playwright";

import { expect, test } from "./app";

test.use({ disc: "seed = 5\n[disc]\n[[disc.tracks]]\nsectors = 600\n" });

interface Inside {
  __TAURI_INTERNALS__: { invoke: (command: string) => Promise<unknown> };
}

test("a blocked drive is explained and does not keep the window open", async ({
  app: { page, process: program },
}) => {
  // Whoever reads from this pipe waits for ever, like for a drive that Windows blocks.
  const path = `\\\\.\\pipe\\copycraft-e2e-${program.pid}`;
  let asked = () => {};
  const waiting = new Promise<void>((done) => (asked = done));
  const pipe = createServer((socket) => {
    socket.on("error", () => undefined);
    asked();
  });
  await new Promise<void>((done) => pipe.listen(path, done));
  try {
    await expect(page.getByRole("row")).toHaveCount(2);
    // The real drives stay untouched: the question for them goes to the pipe.
    const first = await page.evaluate(async (path) => {
      const inside = window as never as Inside;
      const real = window.fetch;
      const headers = { "Content-Type": "application/json", "Tauri-Response": "ok" };
      window.fetch = async (to, options) => {
        const command = String(to).split("/").pop();
        if (command === "start_source") return new Response('"patched"', { headers });
        if (command !== "drives") return real(to, options);
        const body = JSON.stringify({ source: { kind: "simulated", path } });
        return real(String(to).replace(/drives$/, "disc"), { ...options, body });
      };
      return inside.__TAURI_INTERNALS__.invoke("start_source");
    }, path);
    expect(first).toBe("patched");

    await page.getByRole("button", { name: "Look for drives" }).click();
    await expect(page.getByText("Looking for drives…")).toBeVisible();
    await waiting;
    await expect(page.getByText(/Windows may be reading the disc/)).toBeVisible();
    const { violations } = await new AxeBuilder({ page }).setLegacyMode(true).analyze();
    expect(violations.map((v) => v.id)).toEqual([]);

    const ended = new Promise((done) => program.once("exit", () => done("ended")));
    // Without /F this asks the window to close, like the cross in its corner.
    execFileSync("taskkill", ["/PID", String(program.pid)]);
    const late = new Promise((done) => setTimeout(done, process.env.CI ? 15_000 : 2_000, "late"));
    expect(await Promise.race([ended, late])).toBe("ended");
  } finally {
    pipe.close();
  }
});
