import { describe, expect, it } from "vitest";
import { attentionLines, figuresOf, hostEvents, hostLines, updateLines } from "./fleet.ts";
import { fleet, updates } from "./testing/fixtures.ts";

describe("the fleet as rows", () => {
  it("gives each host the word of its state", () => {
    expect(hostLines(fleet).map((line) => [line.host, line.status.label, line.detail])).toStrictEqual([
      ["jao-server", "Converged", "1 stack needs attention"],
      ["nas-01", "Behind", "Behind the target a1b2c3d"],
      ["edge-vps", "Agent unreachable", "Connection timed out, retried every poll"],
      ["lab-pi", "No agent", "The controller has no agent address for this host"],
    ]);
  });

  it("lists the stacks that need attention: failed, then rejected", () => {
    expect(attentionLines(fleet).map((line) => [line.row.directory, line.row.status.label, line.stack])).toStrictEqual([
      ["hosts/jao-server/sharefile", "Failed", "sharefile"],
      ["hosts/jao-server/pihole", "Rejected", "pihole"],
    ]);
  });

  it("counts the stat tiles", () => {
    expect(figuresOf(fleet)).toStrictEqual({ converged: 1, hosts: 4, refused: 0, rejected: 1 });
  });

  it("writes a host's events with their badges and durations", () => {
    expect(
      hostEvents(fleet, "jao-server").map((event) => [event.age, event.result.label, event.duration]),
    ).toStrictEqual([
      ["2 min ago", "Running", "1.2 s"],
      ["2 min ago", "Failed", "3.4 s"],
      ["14 min ago", "Unanswered", "-"],
    ]);
  });

  it("turns the bumps into image update rows", () => {
    expect(updateLines(updates).map((line) => [line.row.directory, line.row.status.label])).toStrictEqual([
      ["hosts/jao-server/vaultwarden", "Proposed"],
    ]);
  });
});
