import { existsSync, mkdirSync, readFileSync } from "node:fs";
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
`,
});

test("the files are called as the preview says", async ({ app }) => {
  const { page, folder } = app;
  const music = join(folder, "music");
  await page.getByLabel("Folder").fill(music);
  await expect(page.getByText("This folder does not exist yet.")).toBeVisible();
  await expect(page.getByText("First file: Track 01.flac")).toBeVisible();
  const details = page.getByRole("region", { name: "Details" });
  await details.getByLabel("Artist").fill("CON");
  await details.getByLabel("Title").fill("AC/DC: Live?");
  await page.getByLabel("Title of track 1").fill("Töne 音");
  await expect(page.getByText("First file: CON_\\AC-DC - Live\\01 Töne 音.flac")).toBeVisible();

  await page.getByText("File names", { exact: true }).click();
  const files = page.getByRole("list", { name: "Preview" }).getByRole("listitem");
  const scheme = page.getByLabel("Scheme", { exact: true });
  const start = page.getByRole("button", { name: "Read tracks" });
  await scheme.fill("{album}/{nr}");
  await expect(page.getByRole("alert")).toHaveText("There is no such placeholder: {nr}");
  await expect(start).toBeDisabled();
  await scheme.fill("{album}/{track}[ - {title}]");
  await page.getByLabel("Instead of :").fill(",");
  await expect(files).toHaveText(["AC-DC, Live\\01 - Töne 音.flac", "AC-DC, Live\\02.flac"]);

  // Two artists on two tracks: a sampler, without anybody saying so.
  await page.getByLabel("Artists per track").check();
  await page.getByLabel("Artist of track 2").fill("Ben");
  await page.getByLabel("Scheme for samplers").fill("{artist}/{track}");
  await expect(files).toHaveText(["CON_\\01.flac", "Ben\\02.flac"]);
  await page.getByLabel("Artist of track 2").fill("");
  await expect(files).toHaveText(["AC-DC, Live\\01 - Töne 音.flac", "AC-DC, Live\\02.flac"]);

  for (const look of ["Dark", "Light"]) {
    const { violations } = await new AxeBuilder({ page }).setLegacyMode(true).analyze();
    expect(violations.map((v) => v.id), look).toEqual([]);
    if (look === "Dark") await page.getByRole("button", { name: "Look: Dark" }).click();
  }
  const planned = await files.allTextContents();
  await start.click();
  await expect(page.getByRole("heading", { name: "Done" })).toBeVisible();
  for (const path of planned) expect(existsSync(join(music, path)), path).toBe(true);
  const bytes = readFileSync(join(music, planned[0]!));
  for (const tag of ["TITLE=Töne 音", "ARTIST=CON", "ALBUM=AC/DC: Live?"]) {
    expect(bytes.includes(tag), tag).toBe(true);
  }

  // Folder and scheme are there again after a restart.
  await app.restart();
  await expect(app.page.getByLabel("Folder")).toHaveValue(music);
  await app.page.getByText("File names", { exact: true }).click();
  await expect(app.page.getByLabel("Scheme", { exact: true })).toHaveValue("{album}/{track}[ - {title}]");
  await app.page.getByRole("button", { name: "Back to the default" }).click();
  await expect(app.page.getByLabel("Scheme", { exact: true })).toHaveValue(/^{albumartist}/);
  mkdirSync(join(folder, "other"));
  await app.page.getByLabel("Folder").fill(join(folder, "other"));
  await expect(app.page.getByText("This folder does not exist yet.")).toHaveCount(0);
});
