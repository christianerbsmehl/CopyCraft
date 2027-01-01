import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

import { AxeBuilder } from "@axe-core/playwright";
import type { Page } from "@playwright/test";

import { expect, test } from "./app";

const icon = (name: string) => resolve(import.meta.dirname, "../src-tauri/icons", name);
const FRONT = icon("128x128.png");
const OWN = icon("32x32.png");

const edition = (id: string, date: string) => ({
  id,
  title: "Tones",
  date,
  media: [{ position: 1, "track-count": 1, tracks: [{ position: 1, title: "One", length: 8000 }] }],
});

/** As the browser does it with a file from the desktop or a picture from a page. */
async function drop(page: Page, bytes: Buffer, name: string, type: string) {
  const data = await page.evaluateHandle(
    ({ bytes, name, type }) => {
      const data = new DataTransfer();
      data.items.add(new File([new Uint8Array(bytes)], name, { type }));
      return data;
    },
    { bytes: [...bytes], name, type },
  );
  await page.dispatchEvent("h1", "dragover", { dataTransfer: data });
  await page.dispatchEvent("h1", "drop", { dataTransfer: data });
}

test.use({
  disc: "seed = 5\n[disc]\n[[disc.tracks]]\nsectors = 600\n",
  answer: JSON.stringify({ releases: [edition("a", "1999"), edition("b", "2010")] }),
  front: FRONT,
});

test("the front comes by itself, and the owner's picture goes first", async ({ app }) => {
  const { page, folder } = app;
  const cover = page.getByRole("group", { name: "Front cover" });
  const picture = cover.getByRole("img", { name: "Front cover of Tones" });
  await expect(cover).toContainText("No picture");
  await page.getByRole("radio", { name: /1999/ }).check();
  await expect(picture).toBeVisible();
  await expect(cover).toContainText("128 × 128");
  // The picture is really drawn, not only announced.
  const drawn = () => picture.evaluate((image: HTMLImageElement) => image.naturalWidth);
  await expect.poll(drawn).toBe(128);

  await drop(page, readFileSync(OWN), "own.png", "image/png");
  await expect(cover).toContainText("32 × 32");
  await expect(cover).toContainText("my own picture");
  await expect.poll(drawn).toBe(32);
  // Another edition does not take it away, and neither does a file that is no picture.
  await page.getByRole("radio", { name: /2010/ }).check();
  await drop(page, Buffer.from("no picture"), "notes.txt", "text/plain");
  await expect(cover.getByRole("alert")).toHaveText("This is neither a JPEG nor a PNG picture.");
  await expect(cover).toContainText("32 × 32");

  await cover.getByRole("button", { name: "Remove" }).click();
  await expect(cover).toContainText("No picture");
  await expect(cover.getByRole("alert")).toHaveCount(0);
  await page.getByRole("radio", { name: /1999/ }).check();
  await expect(cover).toContainText("No picture");
  await cover.getByRole("button", { name: "Look for it again" }).click();
  await expect(cover).toContainText("128 × 128");
  await cover.getByLabel("Choose picture…").setInputFiles(OWN);
  await expect(cover).toContainText("32 × 32");

  for (const look of ["Dark", "Light"]) {
    const { violations } = await new AxeBuilder({ page }).setLegacyMode(true).analyze();
    expect(violations.map((v) => v.id), look).toEqual([]);
    if (look === "Dark") await page.getByRole("button", { name: "Look: Dark" }).click();
  }
  const size = page.viewportSize();
  await page.setViewportSize({ width: 480, height: 700 });
  const wide = () =>
    page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  await expect.poll(wide).toBe(0);
  await page.setViewportSize(size ?? { width: 1200, height: 860 });

  // The same picture in the file and beside it.
  await page.getByLabel("Folder").fill(join(folder, "music"));
  await page.getByLabel("Scheme", { exact: true }).evaluate((field) => field.closest("details")!.setAttribute("open", ""));
  await page.getByLabel("Scheme", { exact: true }).fill("{track}");
  await expect(page.getByText("First file: 01.flac")).toBeVisible();
  await page.getByRole("button", { name: "Read tracks" }).click();
  await expect(page.getByRole("heading", { name: "Done" })).toBeVisible({ timeout: 30_000 });
  const own = readFileSync(OWN);
  expect(readFileSync(join(folder, "music", "cover.png")).equals(own)).toBe(true);
  expect(readFileSync(join(folder, "music", "01.flac")).includes(own)).toBe(true);
});

test("without a picture there is none in the folder, and a dropped file never replaces the page", async ({ app }) => {
  const { page, folder } = app;
  await page.getByRole("radio", { name: /1999/ }).check();
  const cover = page.getByRole("group", { name: "Front cover" });
  await expect(cover).toContainText("128 × 128");
  await cover.getByRole("button", { name: "Remove" }).click();
  await page.getByLabel("Folder").fill(join(folder, "music"));
  await page.getByRole("button", { name: "Read tracks" }).click();
  await expect(page.getByRole("heading", { name: "Done" })).toBeVisible({ timeout: 30_000 });
  // The result is no place for a new picture.
  await drop(page, readFileSync(OWN), "own.png", "image/png");
  await expect(page.getByRole("heading", { name: "Done" })).toBeVisible();
  expect(existsSync(join(folder, "music", "Tones", "cover.png"))).toBe(false);
  expect(existsSync(join(folder, "music", "Tones"))).toBe(true);
});

test("a picture of the archive that is none does not stop anything", async ({ app }) => {
  const { page, folder } = app;
  writeFileSync(join(folder, "cd.cover.png"), "<html>");
  await page.getByRole("radio", { name: /1999/ }).check();
  await expect(page.getByText("The Cover Art Archive does not answer as expected.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Read tracks" })).toBeVisible();
});
