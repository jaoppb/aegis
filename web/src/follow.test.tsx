// How the screens other than the fleet's own follow what is pushed.
import { fireEvent, screen } from "@testing-library/preact";
import { describe, expect, it, vi } from "vitest";
import { type Feed, feed } from "./testing/feed.ts";
import { type Answer, diff, firstPage, fleet, olderPage, stubFetch } from "./testing/fixtures.ts";
import { renderAt } from "./testing/render.tsx";
import { newEvent, reads, send, tick } from "./testing/stream.ts";

const diffKey = "GET /v1/hosts/jao-server/stacks/vaultwarden/diff";
const diffPath = "/hosts/jao-server/stacks/vaultwarden";
const newButton = "New events · show newest";
const minute = 60_000;
const ok = 200;
const snapshot: unknown = { fleet, kind: "snapshot" };
const retargeted: unknown = { fleet: { ...fleet, target: { commit: "c3d4e5f", rejected: [] } }, kind: "snapshot" };
const diffAnswer: Readonly<Record<string, Answer>> = { [diffKey]: { body: diff, status: ok } };
const eventsAnswer: Readonly<Record<string, Answer>> = { "GET /v1/events": { body: firstPage, status: ok } };
const newer: unknown = { events: [newEvent], host: "jao-server", kind: "events" };

interface Opened {
  readonly stub: ReturnType<typeof stubFetch>;
  readonly source: Feed;
}

/** Open `path`, under fake timers, over a stream that sent its snapshot; `others` answers the rest. */
const open = async (path: string, others: Readonly<Record<string, Answer>>): Promise<Opened> => {
  vi.useRealTimers();
  vi.useFakeTimers();
  const source = feed();
  const stub = stubFetch({ "GET /v1/fleet/changes": { feed: source }, "GET /v1/updates": "never", ...others });
  renderAt(path);
  await tick(0);
  await send(source, snapshot);
  return { source, stub };
};

/** A message in which the host at `index` reports another commit. */
const reporting = (index: number): unknown => {
  const host = fleet.hosts[index];
  return { drift: [], kind: "host", status: { ...host, report: { ...host?.report, commit: "b2c3d4e" } } };
};

describe("the stack diff as the fleet changes", () => {
  it("reads again for a new report of its host, keeping the diff on screen", async () => {
    const { source, stub } = await open(diffPath, diffAnswer);
    expect(reads(stub, "/v1/hosts")).toBe(1);
    await send(source, reporting(0));
    expect(reads(stub, "/v1/hosts")).toBe(2);
    expect(screen.getByRole("region", { name: "Desired (git, a1b2c3d)" })).toBeTruthy();
  });

  it("reads again for a new target", async () => {
    const { source, stub } = await open(diffPath, diffAnswer);
    await send(source, retargeted);
    expect(reads(stub, "/v1/hosts")).toBe(2);
  });

  it("does not read again for another host or the same fleet again", async () => {
    const { source, stub } = await open(diffPath, diffAnswer);
    await send(source, reporting(1));
    await send(source, snapshot);
    expect(reads(stub, "/v1/hosts")).toBe(1);
  });
});

/** The events screen with an older page on screen, then a newer event; returns the later stub. */
const behind = async (): Promise<ReturnType<typeof stubFetch>> => {
  const { source } = await open("/events", eventsAnswer);
  const older = stubFetch({ "GET /v1/events": { body: olderPage, status: ok } });
  fireEvent.click(screen.getByRole("button", { name: "Load older events" }));
  await tick(0);
  await send(source, newer);
  return older;
};

describe("the events screen as the fleet changes", () => {
  it("reads its first page again when a newer event arrives", async () => {
    const { source, stub } = await open("/events", eventsAnswer);
    const before = reads(stub, "/v1/events");
    await send(source, newer);
    expect(reads(stub, "/v1/events")).toBe(before + 1);
    expect(screen.queryByRole("button", { name: newButton })).toBeNull();
  });

  it("waits with a note once older events are on screen", async () => {
    const older = await behind();
    expect(reads(older, "/v1/events")).toBe(1);
    expect(screen.getByRole("button", { name: newButton })).toBeTruthy();
  });

  it("reads the newest when the note is used", async () => {
    await behind();
    const page = { ...firstPage, events: [newEvent, ...firstPage.events] };
    const newest = stubFetch({ "GET /v1/events": { body: page, status: ok } });
    fireEvent.click(screen.getByRole("button", { name: newButton }));
    await tick(0);
    expect(reads(newest, "/v1/events")).toBe(1);
    expect(screen.queryByRole("button", { name: newButton })).toBeNull();
  });
});

describe("the image updates as the fleet changes", () => {
  it("reads again when the target commit changes, and only then", async () => {
    const { source, stub } = await open("/", { "GET /v1/updates": { body: { services: [] }, status: ok } });
    await send(source, reporting(1));
    expect(reads(stub, "/v1/updates")).toBe(1);
    await send(source, retargeted);
    expect(reads(stub, "/v1/updates")).toBe(2);
  });
});

describe("the ages of the host's events", () => {
  it("grow between messages", async () => {
    await open("/hosts/jao-server", {});
    expect(screen.getAllByText("2 min ago")).not.toHaveLength(0);
    await tick(minute);
    expect(screen.getAllByText("3 min ago")).not.toHaveLength(0);
  });
});
