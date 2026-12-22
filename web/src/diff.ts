// The panes of the Stack diff screen: the desired and running compose texts compared line by line
// (the longest common subsequence), and the overrides Aegis renders, each line with its kind.
import type { Schemas, StackDiff } from "./api.ts";
import type { DiffLine, DiffLineKind, DiffPane } from "./components/types.ts";

/** Above this many cells the line table is not built, and every line is shown as unchanged. */
const tableLimit = 4_000_000;

const trailingNewline = /\n$/u;

type Compose = Schemas["ComposeText"];
type Node = Schemas["NodeOverride"];

/** The lines of a text, without the empty one after its last newline. */
const splitLines = (text: string): readonly string[] => text.replace(trailingNewline, "").split("\n");

/** The lines of a compose text, or the reason it has none as its one line. */
const linesOf = (compose: Compose): readonly string[] => {
  if (compose.text !== null && compose.text !== undefined) {
    return splitLines(compose.text);
  }
  return [`# ${compose.missing ?? "no compose text"}`];
};

/** The common-subsequence lengths of every suffix pair, row by row in one flat array. */
class SuffixTable {
  private readonly width: number;
  private readonly cells: Uint32Array;

  constructor(left: readonly string[], right: readonly string[]) {
    this.width = right.length + 1;
    this.cells = new Uint32Array((left.length + 1) * this.width);
    for (let row = left.length - 1; row >= 0; row -= 1) {
      for (let column = right.length - 1; column >= 0; column -= 1) {
        this.cells[row * this.width + column] = this.lengthAt(row, column, left[row] === right[column]);
      }
    }
  }

  /** The length at (row, column): one more than the diagonal when the lines match, else the longer neighbour. */
  private lengthAt(row: number, column: number, isSame: boolean): number {
    if (isSame) {
      return this.at(row + 1, column + 1) + 1;
    }
    return Math.max(this.at(row + 1, column), this.at(row, column + 1));
  }

  at(row: number, column: number): number {
    return this.cells[row * this.width + column] ?? 0;
  }
}

/** The lines of each side the other side shares. */
interface Shared {
  readonly left: Set<number>;
  readonly right: Set<number>;
}

/** Walk the table from the start, keeping the matched lines of both sides. */
const sharedLines = (left: readonly string[], right: readonly string[]): Shared => {
  const shared: Shared = { left: new Set<number>(), right: new Set<number>() };
  const table = new SuffixTable(left, right);
  const place = { column: 0, row: 0 };
  while (place.row < left.length && place.column < right.length) {
    step(place, { left, right, shared, table });
  }
  return shared;
};

interface Walk {
  readonly left: readonly string[];
  readonly right: readonly string[];
  readonly shared: Shared;
  readonly table: SuffixTable;
}

/** One step of the walk: a match moves both sides, otherwise the side that keeps the longer subsequence. */
const step = (place: { row: number; column: number }, walk: Walk): void => {
  if (walk.left[place.row] === walk.right[place.column]) {
    walk.shared.left.add(place.row);
    walk.shared.right.add(place.column);
    place.row += 1;
    place.column += 1;
    return;
  }
  if (walk.table.at(place.row + 1, place.column) >= walk.table.at(place.row, place.column + 1)) {
    place.row += 1;
    return;
  }
  place.column += 1;
};

const numbered = (lines: readonly string[], kindOf: (index: number) => DiffLineKind): readonly DiffLine[] =>
  lines.map((text, index) => ({ kind: kindOf(index), number: index + 1, text }));

/** The kind of a line of one side: shared, or only on that side (`only`). */
const sideKind =
  (lines: Set<number> | undefined, only: DiffLineKind) =>
  (index: number): DiffLineKind => {
    if (lines === undefined || lines.has(index)) {
      return "same";
    }
    return only;
  };

/** The shared lines of both sides, or none when the texts are too long to compare. */
const sharedOf = (desired: readonly string[], running: readonly string[]): Shared | undefined => {
  if (desired.length * running.length > tableLimit) {
    return undefined;
  }
  return sharedLines(desired, running);
};

/** The desired and running panes, a line only on one side marked added (git) or removed (running). */
const composePanes = (diff: StackDiff, host: string): { readonly desired: DiffPane; readonly running: DiffPane } => {
  const desired = linesOf(diff.contents.composes.desired);
  const running = linesOf(diff.contents.composes.running);
  const shared = sharedOf(desired, running);
  return {
    desired: {
      heading: `Desired (git, ${diff.commits.target})`,
      lines: numbered(desired, sideKind(shared?.left, "added")),
    },
    running: {
      heading: `Running (${host}, ${diff.commits.reported ?? "no report"})`,
      lines: numbered(running, sideKind(shared?.right, "removed")),
    },
  };
};

/** The lines of one node's override: its compose, then its Caddyfile when it has one. */
const nodeLines = (node: Node): readonly string[] => {
  const compose = [`# node ${node.node}`, ...splitLines(node.compose)];
  if (node.caddyfile === null || node.caddyfile === undefined) {
    return compose;
  }
  return [...compose, `# Caddyfile of ${node.node}`, ...splitLines(node.caddyfile)];
};

type OverrideHeading =
  "Rendered override (generated by Aegis, tailnet name is a placeholder)" | "Rendered override (generated by Aegis)";

const overrideHeading = (source: Schemas["TailnetSource"]): OverrideHeading => {
  if (source === "placeholder") {
    return "Rendered override (generated by Aegis, tailnet name is a placeholder)";
  }
  return "Rendered override (generated by Aegis)";
};

/** The override pane: each node's compose and Caddyfile, every line generated by Aegis. */
const overridePane = (diff: StackDiff): DiffPane => {
  const { overrides } = diff.contents;
  const generated = (): "generated" => "generated";
  return { heading: overrideHeading(overrides.source), lines: numbered(overrides.nodes.flatMap(nodeLines), generated) };
};

/** Whether there is nothing to show: the host runs what git says, and no override is rendered. */
const isUnchanged = (diff: StackDiff): boolean =>
  diff.difference.kind === "same" && diff.contents.overrides.nodes.length === 0;

export { composePanes, isUnchanged, overridePane };
