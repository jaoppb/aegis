// Writes src/styles/tokens.css from tokens/figma-variables.json (`pnpm tokens`), or with --check fails
// when the committed file is not what it would write (`pnpm tokens:check`, part of `just web-check`).

import { readFile, writeFile } from "node:fs/promises";
import process from "node:process";
import { cssOf, snapshotOf } from "./tokens-css.ts";

const snapshotUrl = new URL("../tokens/figma-variables.json", import.meta.url);
const cssUrl = new URL("../src/styles/tokens.css", import.meta.url);

const css = cssOf(snapshotOf(await readFile(snapshotUrl, "utf8")));

const isChecking: boolean = process.argv.includes("--check");
const isStale: boolean = isChecking && (await readFile(cssUrl, "utf8")) !== css;

if (isStale) {
  process.stderr.write("src/styles/tokens.css is stale: run `pnpm --dir web tokens` and commit it\n");
  process.exitCode = 1;
}
if (!isChecking) {
  await writeFile(cssUrl, css);
}
