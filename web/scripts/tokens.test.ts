import { readFile } from "node:fs/promises";
import { describe, expect, it } from "vitest";
import { cssOf, propertyOf, snapshotOf, valueIn } from "./tokens-css.ts";

const read = async (path: string): Promise<string> => await readFile(new URL(path, import.meta.url), "utf8");

const snapshot = snapshotOf(await read("../tokens/figma-variables.json"));
const design: string = await read("../../DESIGN.md");

const variables = snapshot.collections.flatMap((collection) => collection.variables);
const colourVariables = variables.filter((variable) => variable.type === "COLOR");
const dark = "Dark";
const light = "Light";

/** A row of DESIGN.md's Colors table: its token names and their "dark light" values. */
const coloursOfRow = (row: RegExpMatchArray): readonly (readonly [string, string])[] => {
  const { name = "", suffix, dark: darkCell = "", light: lightCell = "" } = row.groups ?? {};
  const darks = darkCell.match(/#[0-9a-f]{6}/gu) ?? [];
  const lights = lightCell.match(/#[0-9a-f]{6}/gu) ?? [];
  const names = [...new Set([name, `${name}${suffix ?? ""}`])];
  return names.map((each, index) => [each, `${darks[index] ?? ""} ${lights[index] ?? ""}`] as const);
};

/** The colour values DESIGN.md's Colors table gives each token, as "dark light". */
const designColours = (): ReadonlyMap<string, string> => {
  const rows = design.matchAll(
    /^\| `(?<name>[a-z]+\/[a-z-]+)`(?:, `(?<suffix>-[a-z]+)`)? \| (?<dark>[^|]*#[^|]+) \| (?<light>[^|]+) \|/gmu,
  );
  return new Map([...rows].flatMap(coloursOfRow));
};

describe("the token snapshot", () => {
  it("is what tokens.css was generated from", async () => {
    expect(await read("../src/styles/tokens.css")).toBe(cssOf(snapshot));
  });

  it("names every variable DESIGN.md documents, under its Figma name", () => {
    const colours = designColours();
    const missing = variables.filter(
      (variable) => !(design.includes(`\`${variable.name}\``) || colours.has(variable.name)),
    );
    expect(missing.map((variable) => variable.name)).toStrictEqual([]);
  });

  it("has the colours of DESIGN.md in both modes", () => {
    const colours = designColours();
    const differing = colourVariables.filter(
      (variable) => colours.get(variable.name) !== `${valueIn(variable, dark)} ${valueIn(variable, light)}`,
    );
    expect(differing.map((variable) => variable.name)).toStrictEqual([]);
    expect(colours.size).toBe(colourVariables.length);
  });

  it("has the spacing, type sizes and radii of DESIGN.md", () => {
    const sizes = variables.filter((variable) => variable.type === "FLOAT" && variable.name !== "radius/full");
    const undocumented = sizes.filter((variable) => {
      const value = valueIn(variable, "Mode 1").replace("px", "");
      return !new RegExp(`\`${variable.name}\` (?:\\| )?${value}(?:px)?\\b`, "u").test(design);
    });
    expect(undocumented.map((variable) => variable.name)).toStrictEqual([]);
    expect(design).toContain('full: "999px"');
  });

  it("names a custom property after its variable", () => {
    expect(propertyOf("status/ok-tint")).toBe("--status-ok-tint");
  });

  it("refuses a snapshot that is not one", () => {
    expect(() => snapshotOf('{"file": "x"}')).toThrow("the snapshot has no collections");
  });
});
