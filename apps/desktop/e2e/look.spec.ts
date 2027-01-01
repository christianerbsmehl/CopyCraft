import { join } from "node:path";

import { AxeBuilder } from "@axe-core/playwright";
import type { Page } from "@playwright/test";

import { expect, test } from "./app";

/** Two sectors always read the same wrong bytes, and the drive reports them. */
const DAMAGED = `
seed = 5
[disc]
[[disc.tracks]]
sectors = 400
[[disc.tracks]]
sectors = 500
[drive]
c2 = { hit = 1.0 }
[[faults]]
kind = "stuck"
bytes = 2
from = 600
to = 602
`;

async function noFindings(page: Page) {
  // The usual mode opens a page of its own, which this window cannot.
  const { violations } = await new AxeBuilder({ page }).setLegacyMode(true).analyze();
  const found = violations.map(({ id, nodes }) => `${id}: ${nodes.map((n) => n.html).join(" | ")}`);
  expect(found).toEqual([]);
}

test.use({ disc: DAMAGED });

for (const look of ["Dark", "Light"]) {
  test(`axe finds nothing: ${look}`, async ({ app: { page, folder } }) => {
    if (look === "Light") await page.getByRole("button", { name: "Look: Dark" }).click();
    await expect(page.getByRole("button", { name: `Look: ${look}` })).toBeVisible();
    await expect(page.getByRole("row")).toHaveCount(3);
    await noFindings(page);
    await page.getByLabel("Folder").fill(join(folder, "music"));
    await page.getByRole("button", { name: "Read tracks" }).click();
    await expect(page.getByRole("heading", { name: "Done" })).toBeVisible();
    await expect(page.getByRole("region", { name: "Error correction" })).toContainText("0 of 1");
    // The heading flickers in; its colours count only afterwards.
    await page.evaluate(() => Promise.all(document.getAnimations().map((a) => a.finished)));
    await noFindings(page);
  });
}

test("everything works with the keyboard, and choices are remembered", async ({ app }) => {
  const { page, folder } = app;
  await expect(page.getByRole("row")).toHaveCount(3);
  const reach = async (name: string | RegExp, role: "button" | "checkbox" | "textbox") => {
    const wanted = page.getByRole(role, { name });
    for (let tabs = 0; tabs < 25; tabs++) {
      if (await wanted.evaluate((element) => element === document.activeElement)) return;
      await page.keyboard.press("Tab");
    }
    throw new Error(`${name} cannot be reached`);
  };
  await reach("Look: Dark", "button");
  await page.keyboard.press("Enter");
  await reach("Track 1", "checkbox");
  await page.keyboard.press("Space");
  await expect(page.getByLabel("Track 1", { exact: true })).not.toBeChecked();
  await reach("Folder", "textbox");
  await page.keyboard.type(join(folder, "music"));
  await reach("Read tracks", "button");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "Done" })).toBeVisible();

  await page.getByLabel("Language").selectOption("de");
  await page.reload();
  await expect(page.getByRole("button", { name: "Design: Hell" })).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("lang", "de");
});

test("a narrow window and large type need no sideways scrolling", async ({ app: { page } }) => {
  await expect(page.getByRole("row")).toHaveCount(3);
  // Like the smallest window, 480 pixels, and like 200 % in a window of 960.
  await page.setViewportSize({ width: 480, height: 700 });
  const wide = () =>
    page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  await expect.poll(wide).toBe(0);
});

test("a simulated disc is never looked up", async ({ app: { page } }) => {
  const ctdb = page.getByRole("checkbox", { name: "Compare with the CTDB database" });
  await expect(ctdb).toBeDisabled();
  await expect(ctdb).not.toBeChecked();
  // Without the database there is nothing to repair with.
  await expect(page.getByRole("checkbox", { name: "Try to repair first" })).toBeDisabled();
});

test("the true angle is a choice, not the default", async ({ app: { page, folder } }) => {
  const real = page.getByRole("button", { name: "True angle" });
  await expect(real).toHaveAttribute("aria-pressed", "false");
  await real.click();
  await page.getByLabel("Folder").fill(join(folder, "music"));
  await page.getByRole("button", { name: "Read tracks" }).click();
  await expect(page.getByRole("heading", { name: "Done" })).toBeVisible();
  // Two sectors tell no direction, and nothing is made up.
  await expect(page.getByText("its angle is unknown")).toBeVisible();
  await page.evaluate(() => Promise.all(document.getAnimations().map((a) => a.finished)));
  await noFindings(page);
  await page.reload();
  await expect(real).toHaveAttribute("aria-pressed", "true");
});

test("a click on the picture tells about the place", async ({ app: { page, folder } }) => {
  const details = page.getByRole("region", { name: "Places with trouble" });
  await expect(page.getByRole("row")).toHaveCount(3);
  await expect(details).toHaveCount(0);
  await page.getByLabel("Folder").fill(join(folder, "music"));
  await page.getByRole("button", { name: "Read tracks" }).click();
  await expect(page.getByRole("heading", { name: "Done" })).toBeVisible();

  // The first place shows up by itself: 200 sectors after the start of track 2.
  await expect(details).toContainText("Place 1 of 1");
  await expect(details).toContainText("Track 2, 0:02");
  await expect(details).toContainText("Sectors 600 to 601");
  await expect(details).toContainText("Error reported, sectors: 2");
  await expect(details).toContainText(/The drive reported an error|C2 report of unproven quality/);
  await expect(page.locator("[data-band='2'] [data-mark]")).toBeVisible();

  const click = async (track: number, share: number) => {
    const band = page.locator(`[data-band='${track}']`);
    const { width, height } = (await band.boundingBox())!;
    await band.click({ position: { x: share * width, y: height / 2 } });
  };
  await click(1, 0.5);
  await expect(details).toContainText("Nothing stood out here");
  await expect(details).toContainText("Track 1, 0:02");
  await click(2, 0.4);
  await expect(details).toContainText("Place 1 of 1");
  // The same with the keyboard.
  await click(1, 0.5);
  await expect(details).toContainText("Nothing stood out here");
  await details.getByRole("button", { name: "Next" }).press("Enter");
  await expect(details).toContainText("Place 1 of 1");

  await page.getByRole("button", { name: "Back to the disc" }).click();
  await expect(details).toHaveCount(0);
});
