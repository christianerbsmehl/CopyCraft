import { AxeBuilder } from "@axe-core/playwright";
import type { Page } from "@playwright/test";

import { expect, test } from "./app";

test.use({ disc: "seed = 5\n[disc]\n[[disc.tracks]]\nsectors = 600\n" });

interface Inside {
  __TAURI_INTERNALS__: { invoke: (command: string) => Promise<unknown> };
  asked: string[];
}

/** Puts a drive in front that is none, and answers for the services. Nothing leaves the computer. */
async function pretend(page: Page) {
  const first = await page.evaluate(async () => {
    const inside = window as never as Inside;
    const simulated = await inside.__TAURI_INTERNALS__.invoke("start_source");
    const source = { kind: "drive", letter: "Q" };
    inside.asked = [];
    const answer = (command: string, online: boolean) => {
      switch (command) {
        case "start_source":
          return source;
        case "drives":
          return [{ source, name: "Pretended drive", problem: null }];
        case "album":
        case "keep_album":
          return null;
        case "names":
          return online ? { kind: "found", exact: true, releases: [] } : { kind: "off" };
        case "cover":
          return { own: false, picture: null, problem: null };
      }
    };
    // All commands go this way.
    const real = window.fetch;
    window.fetch = async (to, options) => {
      const command = String(to).split("/").pop()!;
      if (command === "disc") {
        return real(to, { ...options, body: JSON.stringify({ source: simulated }) });
      }
      const sent = typeof options?.body === "string" ? JSON.parse(options.body) : {};
      const found = answer(command, sent.online);
      if (found === undefined) return real(to, options);
      if ("online" in sent) inside.asked.push(`${command} ${sent.online}`);
      const headers = { "Content-Type": "application/json", "Tauri-Response": "ok" };
      return new Response(JSON.stringify(found), { headers });
    };
    return inside.__TAURI_INTERNALS__.invoke("start_source");
  });
  // Otherwise the next click would go to the real drives.
  expect(first).toEqual({ kind: "drive", letter: "Q" });
  await page.getByRole("button", { name: "Look for drives" }).click();
  await page.getByLabel("Drive", { exact: true }).selectOption({ label: "Q: Pretended drive" });
  await expect(page.getByRole("row")).toHaveCount(2);
}

const asked = (page: Page) => page.evaluate(() => (window as never as Inside).asked);

test("nobody is asked about a disc unless the owner wants it", async ({ app: { page } }) => {
  const lookup = page.getByRole("checkbox", { name: "Look up names and cover online" });
  // Simulated discs are never looked up.
  await expect(lookup).toBeDisabled();
  await expect(lookup).not.toBeChecked();

  await pretend(page);
  await expect(lookup).toBeChecked();
  await expect(page.getByText("MusicBrainz does not know this disc.")).toBeVisible();
  expect(new Set(await asked(page))).toEqual(new Set(["names true", "cover true"]));
  await lookup.focus();
  await page.keyboard.press("Space");
  await expect(lookup).not.toBeChecked();

  // Still off after a restart of the window.
  await page.reload();
  await expect(page.getByRole("row")).toHaveCount(2);
  await pretend(page);
  await expect(lookup).not.toBeChecked();
  await expect.poll(() => asked(page)).toContain("names false");
  expect((await asked(page)).filter((question) => question.endsWith("true"))).toEqual([]);
  await page.getByLabel("Title of track 1").fill("Mine");

  // Switched on, it makes up for it and leaves alone what was typed.
  await lookup.check();
  await expect(page.getByText("MusicBrainz does not know this disc.")).toBeVisible();
  await expect.poll(() => asked(page)).toContain("cover true");
  await expect(page.getByLabel("Title of track 1")).toHaveValue("Mine");
  const { violations } = await new AxeBuilder({ page }).setLegacyMode(true).analyze();
  expect(violations.map((v) => v.id)).toEqual([]);
});
