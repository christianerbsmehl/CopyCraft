// Writes the licences of everything that is built into the programs: node tools/licenses.mjs TARGET OUT
// Needs the crates (cargo fetch) and apps/desktop/dist/licenses.md, which the build of the pages writes.
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";

const [target, out] = process.argv.slice(2);
if (!target || !out) throw new Error("usage: node tools/licenses.mjs TARGET OUT");
const root = resolve(import.meta.dirname, "..");
const pages = join(root, "apps/desktop/dist/licenses.md");
if (!existsSync(pages)) throw new Error(`${pages} is missing: npm run build in apps/desktop`);

const metadata = JSON.parse(
  execFileSync(
    "cargo",
    ["metadata", "--format-version=1", "--locked", "--filter-platform", target],
    { cwd: root, maxBuffer: 1 << 28, encoding: "utf8" },
  ),
);
const packages = new Map(metadata.packages.map((p) => [p.id, p]));
const nodes = new Map(metadata.resolve.nodes.map((n) => [n.id, n]));

// Everything the two programs need, without what only tests use.
const needed = new Set();
const open = metadata.packages
  .filter((p) => p.source === null && ["copycraft-cli", "copycraft-app"].includes(p.name))
  .map((p) => p.id);
if (open.length !== 2) throw new Error("the programs are missing in the workspace");
while (open.length > 0) {
  const id = open.pop();
  if (needed.has(id)) continue;
  needed.add(id);
  for (const dep of nodes.get(id).deps)
    if (dep.dep_kinds.some((kind) => kind.kind !== "dev")) open.push(dep.pkg);
}

const texts = new Map();
const bare = [];
for (const id of needed) {
  const { name, version, license, license_file, manifest_path, repository, source } = packages.get(id);
  if (source === null) continue;
  const label = `${name} ${version} (${license ?? license_file}) ${repository ?? ""}`.trim();
  const folder = dirname(manifest_path);
  const files = readdirSync(folder, { withFileTypes: true })
    .filter((file) => file.isFile() && /^(licen[cs]e|copying|notice|unlicense|copyright)/i.test(file.name))
    .map((file) => file.name);
  if (license_file && !files.includes(license_file)) files.push(license_file);
  if (files.length === 0) bare.push(label);
  for (const file of files) {
    const text = readFileSync(join(folder, file), "utf8").replaceAll("\r\n", "\n").trim();
    texts.set(text, [...(texts.get(text) ?? []), label]);
  }
}

const line = "=".repeat(80);
const parts = [
  "CopyCraft contains the following software of others. CopyCraft itself is under the GNU General",
  "Public License, version 3 or later, see LICENSE.txt.",
];
for (const [text, users] of [...texts].sort((a, b) => (a[1][0] < b[1][0] ? -1 : 1)))
  parts.push(line, [...new Set(users)].sort().join("\n"), "", text, "");
if (bare.length > 0)
  parts.push(line, "These packages name their licence, but contain no text of it:", "", ...bare.sort(), "");
parts.push(line, "Packages in the pages of the app:", "", readFileSync(pages, "utf8"));
writeFileSync(out, parts.join("\n"));
console.log(`${needed.size} packages, ${texts.size} texts, ${bare.length} without a text`);
