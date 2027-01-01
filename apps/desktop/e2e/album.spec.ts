import { join } from "node:path";

import { AxeBuilder } from "@axe-core/playwright";

import { expect, test } from "./app";

test.use({
  disc: `
seed = 5
[disc]
[[disc.tracks]]
sectors = 600
[[disc.tracks]]
sectors = 600
[[disc.tracks]]
sectors = 600
`,
});

test("everything about a disc can be typed with the keyboard", async ({ app: { page, folder } }) => {
  const keys = page.keyboard;
  const details = page.getByRole("region", { name: "Details" });
  await details.getByLabel("Artist").focus();
  await keys.type("Ann");
  await keys.press("Tab");
  await keys.type("Töne 音");
  await expect(details.getByLabel("Title")).toHaveValue("Töne 音");
  await keys.press("Tab");
  await keys.press("Enter");
  const more = {
    "Year or date": "2004",
    Genre: "Jazz",
    Performer: "Ben",
    Composer: "Cleo",
    Label: "Lab",
    "Catalogue number": "C 1",
    Barcode: "4001",
    "Disc number": "2",
    "Number of discs": "3",
    Comment: "two words",
  };
  for (const [name, text] of Object.entries(more)) {
    await keys.press("Tab");
    await expect(details.getByLabel(name, { exact: true })).toBeFocused();
    await keys.type(text);
    await expect(details.getByLabel(name, { exact: true })).toHaveValue(text);
  }

  // F2 leads to the title, the arrows to the next track.
  const title = (track: number) => page.getByLabel(`Title of track ${track}`);
  await page.getByLabel("Track 2", { exact: true }).focus();
  await keys.press("F2");
  await expect(title(2)).toBeFocused();
  await keys.type("Two");
  await keys.press("ArrowDown");
  await keys.type("Three");
  await keys.press("ArrowUp");
  await keys.press("ArrowUp");
  await keys.type("One");
  for (const [at, text] of ["One", "Two", "Three"].entries()) {
    await expect(title(at + 1)).toHaveValue(text);
  }

  await page.setViewportSize({ width: 1200, height: 860 });
  await page.getByLabel("Folder").fill(join(folder, "music"));
  await page.getByRole("button", { name: "Read tracks" }).click();
  await expect(page.getByRole("heading", { name: "Done" })).toBeVisible();
  await expect(page.getByRole("row").nth(3)).toContainText("Three");
  await page.getByRole("button", { name: "Back to the disc" }).click();
  await expect(title(3)).toHaveValue("Three");
});

test("one change reaches all ticked tracks", async ({ app: { page } }) => {
  const box = (track: number) => page.getByLabel(`Track ${track}`, { exact: true });
  const artist = (track: number) => page.getByLabel(`Artist of track ${track}`);
  await box(1).uncheck();
  await page.getByLabel("New text").fill("Cleo");
  await page.getByRole("button", { name: "Apply (2)" }).press("Enter");
  // The fields appear as soon as somebody has an artist of their own.
  await expect(artist(1)).toHaveValue("");
  await expect(artist(2)).toHaveValue("Cleo");
  await expect(artist(3)).toHaveValue("Cleo");

  await page.getByRole("button", { name: "Invert selection" }).click();
  await expect(box(1)).toBeChecked();
  await expect(box(2)).not.toBeChecked();
  await page.getByLabel("Change in ticked tracks").selectOption("Composer");
  await page.getByRole("button", { name: "Apply (1)" }).click();
  await expect(page.getByLabel("Composer of track 1")).toHaveValue("Cleo");
  await expect(page.getByLabel("Composer of track 2")).toHaveValue("");
  // The field stays, even if nobody has anything of their own any more.
  await page.getByLabel("Composer of track 1").fill("");
  await artist(3).fill("");
  await artist(2).fill("");
  await expect(artist(2)).toBeFocused();

  await page.getByText("More details").click();
  for (const look of ["Dark", "Light"]) {
    const { violations } = await new AxeBuilder({ page }).setLegacyMode(true).analyze();
    expect(violations.map((v) => v.id), look).toEqual([]);
    if (look === "Dark") await page.getByRole("button", { name: "Look: Dark" }).click();
  }
  await page.setViewportSize({ width: 480, height: 700 });
  const wide = () =>
    page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  await expect.poll(wide).toBe(0);
});
