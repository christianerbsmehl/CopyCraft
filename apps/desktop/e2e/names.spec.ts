import { join } from "node:path";

import { AxeBuilder } from "@axe-core/playwright";

import { expect, test } from "./app";

/** Two tracks of 10 and 20 seconds. */
const DISC = `
seed = 5
[disc]
[[disc.tracks]]
sectors = 750
[[disc.tracks]]
sectors = 1500
`;
const edition = (id: string, more: object) => ({
  id,
  title: "Tones",
  "artist-credit": [{ name: "Ann", joinphrase: " & " }, { name: "Ben" }],
  media: [
    {
      position: 1,
      "track-count": 2,
      tracks: [
        { position: 1, title: "First light", length: 10_000 },
        { position: 2, title: "Second wind", length: 20_000, "artist-credit": [{ name: "Cleo" }] },
      ],
    },
  ],
  ...more,
});
const LABEL = { "catalog-number": "LAB 7", label: { name: "Lab" } };

test.use({ disc: DISC });

test.describe("two similar discs", () => {
  const releases = [
    edition("a", { date: "1999", country: "DE", barcode: "4001", "label-info": [LABEL] }),
    edition("b", { date: "2010-03", country: "XW", disambiguation: "remaster" }),
  ];
  test.use({ answer: JSON.stringify({ releases }) });

  test("the owner chooses the edition", async ({ app: { page } }) => {
    // Without a click there are suggestions, but nothing is decided.
    const album = page.getByRole("region", { name: "Album" });
    await expect(album).toContainText("Discs with tracks of similar length: 2");
    await expect(album.getByRole("radio", { name: /None of these/ })).toBeChecked();
    const title = (track: number) => page.getByLabel(`Title of track ${track}`);
    const artist = (track: number) => page.getByLabel(`Artist of track ${track}`);
    await expect(title(1)).toHaveValue("");
    const old = album.getByRole("radio", { name: /1999/ });
    await expect(album).toContainText("Ann & Ben");
    await expect(album).toContainText("Germany · 1999 · Lab LAB 7 · Barcode 4001");
    await expect(album).toContainText("Worldwide · 2010-03 · remaster");

    await old.focus();
    await page.keyboard.press("Space");
    await expect(title(1)).toHaveValue("First light");
    // Only an artist who is not that of the album is named.
    await expect(artist(1)).toHaveValue("");
    await expect(artist(1)).toHaveAttribute("placeholder", "Ann & Ben");
    await expect(artist(2)).toHaveValue("Cleo");

    // Another choice costs no work.
    await title(1).fill("Dawn");
    await album.getByRole("radio", { name: /2010/ }).check();
    await expect(title(1)).toHaveValue("First light");
    await old.check();
    await expect(title(1)).toHaveValue("Dawn");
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
});

test.describe("a known disc", () => {
  // The disc ID of two tracks with these lengths.
  const releases = [edition("a", { date: "1999" })];
  test.use({ answer: JSON.stringify({ id: "g8EDxSVzGWjSYFehP85oOuwB3g4-", releases }) });

  test("a single edition needs no decision", async ({ app: { page, folder } }) => {
    const album = page.getByRole("region", { name: "Album" });
    await expect(album).toContainText("MusicBrainz knows this disc. Editions: 1");
    await expect(album.getByRole("radio", { name: /Tones/ })).toBeChecked();
    await expect(page.getByLabel("Title of track 1")).toHaveValue("First light");

    // Titles and results leave room for the picture, which can be clicked.
    await page.setViewportSize({ width: 1200, height: 860 });
    await page.getByLabel("Folder").fill(join(folder, "music"));
    await page.getByRole("button", { name: "Read tracks" }).click();
    await expect(page.getByRole("heading", { name: "Done" })).toBeVisible();
    await expect(page.getByRole("row").nth(1)).toContainText("First light");
    expect((await page.locator("[data-band='1']").boundingBox())!.width).toBeGreaterThan(120);
  });
});

test.describe("an answer that makes no sense", () => {
  test.use({ answer: "<html>" });

  test("the disc can still be read", async ({ app: { page } }) => {
    await expect(page.getByRole("region", { name: "Album" })).toContainText("does not answer as expected");
    await expect(page.getByRole("row")).toHaveCount(3);
    await expect(page.getByRole("button", { name: "Read tracks" })).toBeVisible();
  });
});
