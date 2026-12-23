import { describe, expect, it } from "vitest";
import type { Fleet } from "./api.ts";
import { type FleetChange, type Held, isFleetChange, merge } from "./merge.ts";
import { fleet } from "./testing/fixtures.ts";

const read = 1_000_000;
const tenSeconds = 10_000;
const second = 1000;
const half = 500;
const agedAge = 130;
const everyEvent = 4;
const start: Held = { at: read, fleet };
const newest: NonNullable<Fleet["events"]>[number] = {
  commit: "b2c3d4e",
  host: "nas-01",
  result: "running" as const,
  seconds_ago: 0,
};

/** The fleet after `change` arrived ten seconds after the fleet of the fixtures. */
const changed = (change: FleetChange): Fleet | undefined => merge(start, change, read + tenSeconds)?.fleet;

const changes: readonly FleetChange[] = [
  { drift: [], kind: "host", status: { agent: "mapped", confirmation: "confirmed", host: "nas-01", report: null } },
  { events: [newest], host: "nas-01", kind: "events" },
  { kind: "refusals", refusals: [] },
  { approvals_unread: "unreadable", kind: "approvals", pending_approvals: [] },
  { kind: "served", served: [] },
];

describe("a message of the stream", () => {
  it.each(changes)("replaces its own part, however often it arrives: $kind", (change) => {
    const once = merge(start, change, read);
    expect(merge(once, change, read)).toStrictEqual(once);
    expect(once?.fleet.target).toBe(fleet.target);
  });

  it("replaces one host and its drift, in the order of host names", () => {
    const status = { agent: "mapped" as const, confirmation: "confirmed" as const, host: "nas-01", report: null };
    const after = changed({ drift: [{ host: "nas-01", reason: "behind" }], kind: "host", status });
    expect(after?.hosts.map((host) => host.host)).toStrictEqual(["edge-vps", "jao-server", "lab-pi", "nas-01"]);
    expect(after?.hosts.at(-1)).toBe(status);
    expect(after?.drift).toStrictEqual([{ host: "nas-01", reason: "behind" }]);
  });

  it("replaces one host's events and ages the ones it keeps", () => {
    const after = changed({ events: [newest], host: "nas-01", kind: "events" });
    expect(after?.events).toHaveLength(everyEvent);
    expect(after?.events?.at(-1)).toBe(newest);
    expect(after?.events?.[0]?.seconds_ago).toBe(agedAge);
  });

  it("replaces the refusals, what is served and the approvals", () => {
    const refusal = { host: "nas-01", reason: "not_placed" as const, times: { count: 1, seconds_ago: 3 } };
    expect(changed({ kind: "refusals", refusals: [refusal] })?.refusals).toStrictEqual([refusal]);
    expect(changed({ kind: "served", served: [] })?.served).toStrictEqual([]);
    const unread = changed({ approvals_unread: "unreadable", kind: "approvals", pending_approvals: [] });
    expect(unread?.approvals_unread).toBe("unreadable");
  });

  it("keeps the part of a second it did not count", () => {
    const change: FleetChange = { kind: "served", served: [] };
    expect(merge(start, change, read + second + half)?.at).toBe(read + second);
  });

  it("is dropped before any snapshot, and a snapshot replaces everything", () => {
    expect(merge(undefined, { kind: "served", served: [] }, read)).toBeUndefined();
    const empty = { hosts: [] };
    expect(merge(start, { fleet: empty, kind: "snapshot" }, read + half)).toStrictEqual({
      at: read + half,
      fleet: empty,
    });
  });

  it("is known by its kind", () => {
    expect(isFleetChange({ kind: "served", served: [] })).toBe(true);
    expect(isFleetChange({ kind: "weather" })).toBe(false);
    expect(isFleetChange(undefined)).toBe(false);
    expect(isFleetChange({ kind: "toString" })).toBe(false);
  });
});
