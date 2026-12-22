import { render, screen } from "@testing-library/preact";
import { describe, expect, it } from "vitest";
import { violationsIn } from "../test-axe.ts";
import { StatusBadge } from "./status-badge.tsx";
import type { StatusKind } from "./types.ts";

const kinds: readonly (readonly [StatusKind, string])[] = [
  ["ok", "Converged"],
  ["warn", "Pending"],
  ["danger", "Failed"],
  ["neutral", "Unknown"],
];

describe("the status badge", () => {
  it.each(kinds)("shows the %s kind with a word and its colours", async (kind, label) => {
    const { container } = render(<StatusBadge kind={kind} label={label} />);
    expect(screen.getByText(label).className).toContain(`text-status-${kind}`);
    expect(await violationsIn(container)).toStrictEqual([]);
  });
});
