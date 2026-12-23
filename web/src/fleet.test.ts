import { describe, expect, it } from "vitest";
import { attentionLines, figuresOf, hostEvents, hostLines, hostStacks, updateLines } from "./fleet.ts";
import { fleet, servedFleet, taggedFleet, updates } from "./testing/fixtures.ts";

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
});

describe("the rows of nodes with other tags", () => {
  it("lists a stack whose node has other tags, running or not reported", () => {
    const lines = attentionLines(taggedFleet).map((line) => [
      line.row.directory,
      line.row.status.label,
      line.row.detail,
    ]);
    expect(lines).toContainEqual([
      "hosts/jao-server/vaultwarden",
      "Tags drift",
      "vaultwarden: a tag is outside AEGIS_ENROLL_TAGS",
    ]);
    expect(lines).toContainEqual([
      "hosts/jao-server/photos",
      "Tags drift",
      "photos: Tailscale did not apply the tags, retried every poll",
    ]);
  });

  it("shows one row for each stack of a host, the tag drift in place of running", () => {
    const [host] = taggedFleet.hosts;
    if (host === undefined) {
      throw new Error("the fixture has a host");
    }
    const lines = hostStacks(taggedFleet, host);
    const directories = lines.map((line) => line.row.directory);
    expect(new Set(directories).size).toBe(directories.length);
    expect(lines.find((line) => line.stack === "vaultwarden")?.row.status.label).toBe("Tags drift");
    expect(lines.find((line) => line.stack === "sharefile")?.row.status.label).toBe("Failed");
  });
});

describe("the figures, events and updates", () => {
  it("counts the stat tiles", () => {
    expect(figuresOf(fleet)).toStrictEqual({ converged: 1, hosts: 4, refused: 0, rejected: 1 });
  });

  it("writes a host's events with their badges and durations", () => {
    expect(
      hostEvents(fleet, "jao-server", 0).map((event) => [event.age, event.result.label, event.duration]),
    ).toStrictEqual([
      ["2 min ago", "Running", "1.2 s"],
      ["2 min ago", "Failed", "3.4 s"],
      ["14 min ago", "Unanswered", "-"],
    ]);
  });

  it("turns the bumps into image update rows", () => {
    expect(updateLines(fleet, updates).map((line) => [line.row.directory, line.row.status.label])).toStrictEqual([
      ["hosts/jao-server/vaultwarden", "Proposed"],
    ]);
  });
});

describe("the served pages of a row", () => {
  const linksOf = (lines: ReturnType<typeof hostStacks>): Readonly<Record<string, readonly string[]>> =>
    Object.fromEntries(lines.map((line) => [line.stack, (line.row.links ?? []).map((link) => link.address)]));
  const [host] = servedFleet.hosts;
  if (host === undefined) {
    throw new Error("the fixture has a host");
  }

  it("gives routes only to a running stack", () => {
    expect(linksOf(hostStacks(servedFleet, host))).toStrictEqual({
      monitoring: ["monitoring.example.ts.net/grafana", "monitoring.example.ts.net/prometheus"],
      pihole: [],
      sharefile: [],
      vaultwarden: ["vault.example.ts.net/"],
    });
  });

  it("keeps the routes of a running stack with tag drift, and gives them to its image update", () => {
    const drifted = { ...servedFleet, drift: taggedFleet.drift ?? [] };
    const attention = linksOf(attentionLines(drifted));
    expect(attention).toMatchObject({ photos: [], vaultwarden: ["vault.example.ts.net/"] });
    expect(linksOf(updateLines(servedFleet, updates))).toStrictEqual({ vaultwarden: ["vault.example.ts.net/"] });
  });
});
