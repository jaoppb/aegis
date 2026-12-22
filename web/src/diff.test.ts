import { describe, expect, it } from "vitest";
import { composePanes, isUnchanged, overridePane } from "./diff.ts";
import { diff, sameDiff } from "./testing/fixtures.ts";

describe("the stack diff panes", () => {
  it("mark the lines only in git as added and the lines only running as removed", () => {
    const { desired, running } = composePanes(diff, "jao-server");
    expect(desired.lines.map((line) => line.kind)).toStrictEqual(["same", "same", "added", "same"]);
    expect(running.lines.map((line) => line.kind)).toStrictEqual(["same", "same", "removed", "same"]);
  });

  it("render each node's compose and Caddyfile as generated lines", () => {
    const pane = overridePane(diff);
    expect(pane.lines[0]?.text).toBe("# node vault");
    expect(pane.lines.some((line) => line.text === "# Caddyfile of vault")).toBe(true);
    expect(pane.lines.every((line) => line.kind === "generated")).toBe(true);
  });

  it("say a missing compose text in its place", () => {
    const missing = {
      ...diff,
      contents: { ...diff.contents, composes: { ...diff.contents.composes, running: { missing: "no report yet" } } },
    };
    expect(composePanes(missing, "jao-server").running.lines[0]?.text).toBe("# no report yet");
  });

  it("know when there is nothing to show", () => {
    expect([isUnchanged(sameDiff), isUnchanged(diff)]).toStrictEqual([true, false]);
  });
});
