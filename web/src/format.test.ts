import { describe, expect, it } from "vitest";
import { ageOf, attentionOf, durationOf, stacksOf } from "./format.ts";

const quick = 820;
const slow = 1400;
const seconds = 40;
const minutes = 130;
const hours = 7200;
const days = 172_800;
const several = 3;

describe("the formats", () => {
  it("write durations in ms under a second and in s above", () => {
    expect([durationOf(quick), durationOf(slow), durationOf(null)]).toStrictEqual(["820 ms", "1.4 s", "-"]);
  });

  it("write ages in the largest whole unit", () => {
    expect([ageOf(seconds), ageOf(minutes), ageOf(hours), ageOf(days)]).toStrictEqual([
      "40 s ago",
      "2 min ago",
      "2 h ago",
      "2 d ago",
    ]);
  });

  it("count stacks, and the stacks that need attention", () => {
    expect([stacksOf(1), stacksOf(several)]).toStrictEqual(["1 stack", "3 stacks"]);
    expect([attentionOf(1), attentionOf(several)]).toStrictEqual([
      "1 stack needs attention",
      "3 stacks need attention",
    ]);
  });
});
