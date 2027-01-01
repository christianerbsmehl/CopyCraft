import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

import { expect, test } from "@playwright/test";

const source = join(import.meta.dirname, "../src");
const read = (path: string) => readFileSync(join(source, path), "utf8");

type Texts = { [key: string]: string | Texts };
const flat = (texts: Texts, before = ""): Record<string, string> =>
  Object.assign(
    {},
    ...Object.entries(texts).map(([key, value]) =>
      typeof value === "string" ? { [before + key]: value } : flat(value, `${before}${key}.`),
    ),
  );
const de = flat(JSON.parse(read("i18n/de.json")));
const en = flat(JSON.parse(read("i18n/en.json")));

test("both languages have the same texts with the same gaps", () => {
  const gaps = (texts: Record<string, string>) =>
    Object.entries(texts)
      .map(([key, text]) => `${key} ${(text.match(/{{\w+}}/g) ?? []).sort().join(" ")}`)
      .sort();
  expect(gaps(de)).toEqual(gaps(en));
  expect(Object.values(de).filter((text) => text.trim() === "")).toEqual([]);
});

test("the pages ask only for texts that exist", () => {
  const files = readdirSync(source, { recursive: true, encoding: "utf8" });
  const pages = files.filter((name) => name.endsWith(".tsx")).map(read).join("\n");
  const asked = [...pages.matchAll(/["`]([a-z]+\.[a-z_]+)["`]/g)].map((found) => found[1]!);
  expect(asked.length).toBeGreaterThan(30);
  expect(asked.filter((key) => !(key in en))).toEqual([]);
});

test("every code from Rust has a text", () => {
  const types = read("bindings/ipc.ts");
  const codes = (name: string) =>
    [...(types.match(new RegExp(`type ${name} = ([^;]+);`))?.[1] ?? "").matchAll(/"(\w+)"/g)].map(
      (found) => found[1]!,
    );
  const rust = ["event", "grade"].map((name) =>
    readFileSync(join(source, `../../../crates/rip/src/${name}.rs`), "utf8"),
  );
  /** Names of an enum in Rust as they arrive here. */
  const names = (name: string) => {
    const body = rust.join().match(new RegExp(`pub enum ${name} {([\\s\\S]*?)\\n}`))?.[1] ?? "";
    return [...body.matchAll(/^ {4}([A-Z]\w*)/gm)].map((found) =>
      found[1]!.replace(/(?<!^)([A-Z]|\d+)/g, (part) =>
        /\d/.test(part) ? part : `_${part.toLowerCase()}`,
      ).toLowerCase(),
    );
  };
  const wanted = {
    problem: codes("ProblemCode"),
    scheme: codes("SchemeCode"),
    ending: codes("Ending"),
    cell: codes("CellState"),
    state: names("State"),
    warning: names("Warning"),
    reason: names("Reason"),
    note: names("Note"),
  };
  for (const [group, list] of Object.entries(wanted)) {
    expect(list.length, group).toBeGreaterThan(2);
    expect(list.filter((code) => !(`${group}.${code}` in en)), group).toEqual([]);
  }
});
