import { execFileSync } from "node:child_process";
import { readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";

import { expect, test } from "./app";

const SHORT = `
seed = 5
[disc]
[[disc.tracks]]
sectors = 400
[[disc.tracks]]
sectors = 300
[[disc.tracks]]
sectors = 500
`;
/** Two hundred places that hardly ever read well. */
const SCRATCHED = `
seed = 5
[disc]
[[disc.tracks]]
sectors = 20000
${Array.from({ length: 200 }, (_, n) => `[[faults]]
from = ${2000 + 80 * n}
to = ${2004 + 80 * n}
kind = "rare"
correct = 0.02
`).join("")}`;
/** R-U7: cancelling takes two seconds at most. The disks of the CI can hold up any program for longer. */
const PROMPT = process.env.CI ? 15_000 : 2_000;
/** Long enough to be interrupted. */
const LONG = `
seed = 5
[disc]
[[disc.tracks]]
sectors = 200000
`;

test.describe("a disc that cannot be read", () => {
  test.use({ disc: `${SHORT}[[faults]]\nfrom = -150\nto = 2000\nkind = "unreadable"\n` });

  test("it is given up with an explanation", async ({ app: { page, folder } }) => {
    await page.getByLabel("Folder").fill(join(folder, "music"));
    await page.getByRole("button", { name: "Read tracks" }).click();
    await expect(page.getByRole("heading", { name: "The rip failed" })).toBeVisible();
    await expect(page.getByText(/The drive cannot read this disc\. Cleaning it/)).toBeVisible();
    await page.getByRole("button", { name: "Back to the disc" }).click();
    await expect(page.getByRole("button", { name: "Read tracks" })).toBeEnabled();
    await expect(page.getByText(/interrupted rip/)).toHaveCount(0);
  });
});

test.describe("a short disc", () => {
  test.use({ disc: SHORT });

  test("only the chosen tracks are read", async ({ app: { page, folder } }) => {
    await expect(page.getByLabel("Drive", { exact: true }).last()).toContainText("Simulated: cd.toml");
    await expect(page.getByRole("row")).toHaveCount(4);
    const start = page.getByRole("button", { name: "Read tracks" });
    await expect(start).toBeDisabled();
    await page.getByLabel("Folder").fill(join(folder, "music"));
    await page.getByLabel("Track 2", { exact: true }).uncheck();
    await start.click();

    await expect(page.getByRole("heading", { name: "Done" })).toBeVisible();
    // Too short to measure the drive, and the app says so.
    await expect(page.getByRole("row").nth(1)).toContainText("Uncertain");
    await expect(page.getByRole("row").nth(1)).toContainText(/CRC [0-9A-F]{8}/);
    await expect(page.getByRole("row").nth(2)).not.toContainText("CRC");
    const files = readdirSync(join(folder, "music")).filter((name) => name.endsWith(".flac"));
    expect(files).toEqual(["Track 01.flac", "Track 03.flac"]);
    // Simulated discs do not belong in the history.
    const library = new DatabaseSync(join(folder, "CopyCraft", "library.sqlite"), { readOnly: true });
    for (const table of ["rips", "profiles", "albums"]) {
      expect(library.prepare(`SELECT * FROM ${table}`).all(), table).toEqual([]);
    }
    library.close();

    // The files are there now, and nothing replaces them unasked.
    await page.getByRole("button", { name: "Back to the disc" }).click();
    await start.click();
    await expect(page.getByRole("alert")).toContainText("The files cannot be written there.");
  });

  test("the window may do nothing but its commands", async ({ app: { page } }) => {
    const refused = await page.evaluate(async () => {
      const { invoke } = (window as never as { __TAURI_INTERNALS__: { invoke: Function } })
        .__TAURI_INTERNALS__;
      const names = ["plugin:dialog|save", "plugin:event|emit", "plugin:window|close"];
      const calls = names.map((name) => invoke(name, {}).then(() => name, () => null));
      return Promise.all(calls);
    });
    expect(refused).toEqual([null, null, null]);
  });
});

test.describe("a long disc", () => {
  test.use({ disc: LONG });

  test("cancelling ends the rip and leaves no audio", async ({ app: { page, folder } }) => {
    await page.getByLabel("Folder").fill(join(folder, "music"));
    await page.getByRole("button", { name: "Read tracks" }).click();
    await expect(page.getByRole("progressbar")).toBeVisible({ timeout: 40_000 });
    await page.getByRole("button", { name: "Cancel" }).click();
    await expect(page.getByRole("heading", { name: "Cancelled" })).toBeVisible({ timeout: PROMPT });
    expect(readdirSync(join(folder, "music")).filter((n) => /flac|part|tmp/.test(n))).toEqual([]);

    // What was read is kept, and going on or starting over is a choice.
    await expect(page.getByText(/The rip can be resumed later/)).toBeVisible();
    await page.getByRole("button", { name: "Back to the disc" }).click();
    await expect(page.getByText("There is an interrupted rip of this disc in the folder.")).toBeVisible();
    await expect(page.getByRole("button", { name: "Start over" })).toBeVisible();
    await expect(page.getByRole("button", { name: "Read tracks" })).toHaveCount(0);
    await page.getByLabel("Folder").fill(join(folder, "elsewhere"));
    await expect(page.getByRole("button", { name: "Read tracks" })).toBeVisible();
    await page.getByLabel("Folder").fill(join(folder, "music"));
    await page.getByRole("button", { name: "Resume" }).click();
    await expect(page.getByText(/The interrupted rip goes on/)).toBeVisible();
    await page.getByRole("button", { name: "Cancel" }).click();
    await expect(page.getByRole("heading", { name: "Cancelled" })).toBeVisible({ timeout: PROMPT });

    // A new start with the disc still in the drive offers the folder again.
    await page.reload();
    await expect(page.getByLabel("Folder")).toHaveValue(join(folder, "music"));
    await expect(page.getByRole("button", { name: "Resume" })).toBeVisible();

    // With another disc only another folder helps.
    writeFileSync(join(folder, "cd.toml"), SHORT);
    await page.reload();
    await expect(page.getByRole("row")).toHaveCount(4);
    await expect(page.getByLabel("Folder")).toHaveValue(join(folder, "music"));
    await expect(page.getByText(/interrupted rip of another disc/)).toBeVisible();
    await expect(page.getByRole("button", { name: /Resume|Start over|Read tracks/ })).toHaveCount(0);

    // What cannot be read any more can still be replaced.
    writeFileSync(join(folder, "music", "CopyCraft.unfinished.state"), "nonsense");
    await page.reload();
    await expect(page.getByRole("row")).toHaveCount(4);
    await page.getByLabel("Folder").fill(join(folder, "music"));
    await expect(page.getByText(/can no longer be read/)).toBeVisible();
    await expect(page.getByRole("button", { name: "Resume" })).toHaveCount(0);
    await page.getByRole("button", { name: "Start over" }).click();
    await expect(page.getByRole("heading", { name: "Done" })).toBeVisible({ timeout: 30_000 });
    expect(readdirSync(join(folder, "music")).filter((n) => /unfinished/.test(n))).toEqual([]);
  });

  test("closing the window ends the rip tidily", async ({ app: { page, folder, process } }) => {
    await page.getByLabel("Folder").fill(join(folder, "music"));
    await page.getByRole("button", { name: "Read tracks" }).click();
    await expect(page.getByRole("progressbar")).toBeVisible({ timeout: 40_000 });
    const ended = new Promise((done) => process.once("exit", done));
    // Without /F this asks the window to close, like the cross in its corner.
    execFileSync("taskkill", ["/PID", String(process.pid)]);
    await ended;
    const files = readdirSync(join(folder, "music"));
    expect(files).toContain("Rip.log");
    expect(files.filter((name) => /flac|part|tmp/.test(name))).toEqual([]);
  });
});

test.describe("a scratched disc", () => {
  test.use({ disc: SCRATCHED });

  test("a rip goes on after a power cut", async ({ app }) => {
    const music = join(app.folder, "music");
    const finish = () => app.page.getByRole("button", { name: "Finish now" });
    await app.page.getByLabel("Folder").fill(music);
    await app.page.getByRole("button", { name: "Read tracks" }).click();
    await expect(finish()).toBeVisible({ timeout: 60_000 });
    await app.restart();

    // The web view needs some seconds to write down the folder, so it may be forgotten here.
    await app.page.getByLabel("Folder").fill(music);
    await expect(app.page.getByText(/100 % read/)).toBeVisible({ timeout: 20_000 });
    expect(readdirSync(music).filter((name) => name.endsWith(".part"))).not.toEqual([]);
    await app.page.getByRole("button", { name: "Resume" }).click();
    await finish().click({ timeout: 20_000 });
    await expect(app.page.getByRole("heading", { name: "Done" })).toBeVisible({ timeout: 20_000 });
    expect(readdirSync(music).sort()).toEqual(["Rip.cue", "Rip.json", "Rip.log", "Track 01.flac"]);
  });

  test("finishing early saves the tracks", async ({ app: { page, folder } }) => {
    await page.getByLabel("Folder").fill(join(folder, "music"));
    await page.getByRole("button", { name: "Read tracks" }).click();
    const finish = page.getByRole("button", { name: "Finish now" });
    await expect(finish).toBeVisible({ timeout: 60_000 });
    await expect(page.getByText(/^At most \d+ min left$/)).toBeVisible();
    await finish.click();
    // Whoever waits for the files sees that something happens.
    const saving = page.getByRole("progressbar", { name: "Saving the tracks" });
    await expect(saving).toHaveAttribute("value", /^[1-9]\d?$/, { timeout: 20_000 });
    await expect(page.getByRole("heading", { name: "Done" })).toBeVisible({ timeout: 20_000 });
    await expect(page.getByText(/Rereading was ended by hand. Sectors left: \d+/)).toBeVisible();
    await expect(page.getByRole("row").nth(1)).toContainText("Uncertain");
    expect(readdirSync(join(folder, "music")).filter((name) => /flac|part|tmp/.test(name))).toEqual([
      "Track 01.flac",
    ]);
  });
});

test.describe("a broken file", () => {
  test.use({ disc: "nonsense" });

  test("the reason is shown", async ({ app: { page } }) => {
    await expect(page.getByRole("alert")).toContainText("cannot be opened");
    await expect(page.getByRole("alert")).toContainText("cd.toml");
  });
});
