// Turns the snapshot of the Figma variables (tokens/figma-variables.json) into src/styles/tokens.css:
// one CSS custom property per colour variable, named after it ("bg/canvas" is --bg-canvas), and the
// Tailwind theme that maps the utilities onto them and holds the mode-less scales.

/** A variable of a Figma collection, with its value in each mode of the collection. */
interface FigmaVariable {
  readonly name: string;
  readonly type: "COLOR" | "FLOAT";
  readonly values: ReadonlyMap<string, number | string>;
}

/** A Figma variable collection: its modes and its variables. */
interface FigmaCollection {
  readonly collection: string;
  readonly modes: readonly string[];
  readonly variables: readonly FigmaVariable[];
}

/** The snapshot of the variables of one Figma file. */
interface FigmaSnapshot {
  readonly file: string;
  readonly collections: readonly FigmaCollection[];
}

/** The colour mode the page starts in, and the one it switches to. */
const darkMode = "Dark";
const lightMode = "Light";

/** The Tailwind theme namespace of each mode-less collection, by collection name. */
const namespaces: ReadonlyMap<string, string> = new Map([
  ["Radius", "radius"],
  ["Spacing", "spacing"],
  ["Type size", "text"],
]);

const isRecord = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** The field `key` of a value read from JSON, undefined when the value is not an object. */
const field = (value: unknown, key: string): unknown => {
  if (!isRecord(value)) {
    return undefined;
  }
  return value[key];
};

const stringsOf = (value: unknown): readonly string[] => {
  if (!(Array.isArray(value) && value.every((each) => typeof each === "string"))) {
    throw new Error("the snapshot has a list that is not of strings");
  }
  return value;
};

const textOf = (value: unknown, what: string): string => {
  if (typeof value !== "string") {
    throw new Error(`the snapshot's ${what} is not a string`);
  }
  return value;
};

const valuesOf = (value: unknown): ReadonlyMap<string, number | string> => {
  if (!isRecord(value)) {
    throw new Error("a variable of the snapshot has no values");
  }
  const entries = Object.entries(value).filter(
    (entry): entry is [string, number | string] => typeof entry[1] === "number" || typeof entry[1] === "string",
  );
  return new Map(entries);
};

const variableOf = (value: unknown): FigmaVariable => {
  const type = field(value, "type");
  if (type !== "COLOR" && type !== "FLOAT") {
    throw new Error("a variable of the snapshot is neither a colour nor a number");
  }
  return { name: textOf(field(value, "name"), "variable name"), type, values: valuesOf(field(value, "values")) };
};

const collectionOf = (value: unknown): FigmaCollection => {
  const variables = field(value, "variables");
  if (!Array.isArray(variables)) {
    throw new Error("a collection of the snapshot has no variables");
  }
  return {
    collection: textOf(field(value, "collection"), "collection name"),
    modes: stringsOf(field(value, "modes")),
    variables: variables.map(variableOf),
  };
};

/** The snapshot in `text`, the JSON of tokens/figma-variables.json, checked as it is read. */
const snapshotOf = (text: string): FigmaSnapshot => {
  const parsed: unknown = JSON.parse(text);
  const collections = field(parsed, "collections");
  if (!Array.isArray(collections)) {
    throw new Error("the snapshot has no collections");
  }
  return { collections: collections.map(collectionOf), file: textOf(field(parsed, "file"), "file") };
};

/** The custom property of a Figma variable: "bg/canvas" is "--bg-canvas". */
const propertyOf = (name: string): string => `--${name.replaceAll("/", "-")}`;

/** The theme key of a mode-less variable: its name without the collection's prefix ("space/1" is "1"). */
const keyOf = (name: string): string => name.slice(name.indexOf("/") + 1);

/** The value of `variable` in `mode`, as CSS: a number is in pixels. */
const valueIn = (variable: FigmaVariable, mode: string): string => {
  const value = variable.values.get(mode);
  if (value === undefined) {
    throw new Error(`${variable.name} has no value in mode ${mode}`);
  }
  if (typeof value === "number") {
    return `${value}px`;
  }
  return value;
};

const isModed = (collection: FigmaCollection): boolean => collection.modes.includes(darkMode);

const colours = (snapshot: FigmaSnapshot): readonly FigmaVariable[] =>
  snapshot.collections.filter(isModed).flatMap((collection) => collection.variables);

const coloursIn = (snapshot: FigmaSnapshot, mode: string, indent: string): string =>
  colours(snapshot)
    .map((variable) => `${indent}${propertyOf(variable.name)}: ${valueIn(variable, mode)};`)
    .join("\n");

const colourTheme = (snapshot: FigmaSnapshot): string =>
  colours(snapshot)
    .map((variable) => `  --color-${propertyOf(variable.name).slice(2)}: var(${propertyOf(variable.name)});`)
    .join("\n");

const scaleTheme = (collection: FigmaCollection): string => {
  const namespace = namespaces.get(collection.collection);
  const [mode] = collection.modes;
  if (namespace === undefined || mode === undefined) {
    throw new Error(`the collection ${collection.collection} has no Tailwind namespace or no mode`);
  }
  const scale = collection.variables.map(
    (variable) => `  --${namespace}-${keyOf(variable.name)}: ${valueIn(variable, mode)};`,
  );
  return [`  --${namespace}-*: initial;`, ...scale].join("\n");
};

const scales = (snapshot: FigmaSnapshot): string =>
  snapshot.collections
    .filter((collection) => !isModed(collection))
    .map(scaleTheme)
    .join("\n");

/** The text of tokens.css for `snapshot`. */
const cssOf = (snapshot: FigmaSnapshot): string =>
  [
    `/* Generated by scripts/tokens.ts from tokens/figma-variables.json, the variables of the Figma file ${snapshot.file}. Do not edit: refresh the snapshot from Figma and run \`pnpm tokens\`. */`,
    "",
    ":root {",
    "  color-scheme: dark;",
    coloursIn(snapshot, darkMode, "  "),
    "}",
    "",
    "@media (prefers-color-scheme: light) {",
    '  :root:not([data-theme="dark"]) {',
    "    color-scheme: light;",
    coloursIn(snapshot, lightMode, "    "),
    "  }",
    "}",
    "",
    ':root[data-theme="light"] {',
    "  color-scheme: light;",
    coloursIn(snapshot, lightMode, "  "),
    "}",
    "",
    "@theme inline {",
    "  --color-*: initial;",
    colourTheme(snapshot),
    "}",
    "",
    "@theme {",
    scales(snapshot),
    "}",
    "",
  ].join("\n");

export type { FigmaCollection, FigmaSnapshot, FigmaVariable };
export { cssOf, propertyOf, snapshotOf, valueIn };
