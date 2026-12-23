import { act, screen } from "@testing-library/preact";
import { describe, expect, it, vi } from "vitest";
import { violationsIn } from "./test-axe.ts";
import { type Feed, feed } from "./testing/feed.ts";
import { fleet, problem, stubFetch } from "./testing/fixtures.ts";
import { renderAt } from "./testing/render.tsx";
import { reads, send, tick } from "./testing/stream.ts";

const changes = "/v1/fleet/changes";
const staleNote = /^reconnecting, last update/u;
const second = 1000;
const minute = 60_000;
const silence = 45_000;
const longest = 15_000;
const cut = 20;
const forbidden = 403;
const twoSeconds = 2000;
const fourSeconds = 4000;
const eightSeconds = 8000;
const thrice = 3;
/** The waits between reopenings. */
const ladder: readonly number[] = [second, twoSeconds, fourSeconds, eightSeconds, longest, longest];
const snapshot: unknown = { fleet, kind: "snapshot" };
const converged: unknown = { drift: [], kind: "host", status: { ...fleet.hosts[1], confirmation: "confirmed" } };
const convergedEvent = `data: ${JSON.stringify(converged)}\n\n`;

type Stub = ReturnType<typeof stubFetch>;

const setVisibility = (state: DocumentVisibilityState): void => {
  Object.defineProperty(document, "visibilityState", { configurable: true, value: state });
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
};

/** Render the Overview, under fake timers, on a stream that sent its snapshot. */
const live = async (): Promise<{ readonly stub: Stub; readonly source: Feed }> => {
  vi.useRealTimers();
  vi.useFakeTimers();
  setVisibility("visible");
  const source = feed();
  const stub = stubFetch({ "GET /v1/fleet/changes": { feed: source }, "GET /v1/updates": "never" });
  renderAt("/");
  await tick(0);
  await send(source, snapshot);
  return { source, stub };
};

/** From now on the controller cannot be reached. */
const unreachable = (): Stub => stubFetch({ "GET /v1/fleet/changes": "unreachable", "GET /v1/updates": "never" });

/** The requests there were just before and at the end of each wait. */
const climb = async (stub: Stub, waits: readonly number[]): Promise<readonly number[]> => {
  const [wait, ...rest] = waits;
  if (wait === undefined) {
    return [];
  }
  await tick(wait - 1);
  const before = reads(stub, changes);
  await tick(1);
  const after = reads(stub, changes);
  return [before, after, ...(await climb(stub, rest))];
};

describe("the fleet's stream", () => {
  it("replaces one part of the fleet without another request", async () => {
    const { source, stub } = await live();
    await send(source, converged);
    expect(screen.getByText("2 of 4")).toBeTruthy();
    expect(reads(stub, changes)).toBe(1);
  });

  it("reads a message split across chunks", async () => {
    const { source } = await live();
    source.write(convergedEvent.slice(0, cut));
    await tick(0);
    expect(screen.getByText("1 of 4")).toBeTruthy();
    source.write(convergedEvent.slice(cut));
    await tick(0);
    expect(screen.getByText("2 of 4")).toBeTruthy();
  });

  it("reads two messages and a comment in one chunk", async () => {
    const { source } = await live();
    source.write(`:\n\ndata: ${JSON.stringify(snapshot)}\n\n${convergedEvent}`);
    await tick(0);
    expect(screen.getByText("2 of 4")).toBeTruthy();
  });
});

describe("a stream that breaks", () => {
  it("keeps the fleet and says it is reconnecting", async () => {
    const { source } = await live();
    unreachable();
    source.end();
    await tick(0);
    expect(screen.getByText(staleNote)).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("Controller unreachable");
    expect(screen.getByText("1 of 4")).toBeTruthy();
  });

  it("reopens after 1, 2, 4, 8, 15 and 15 s", async () => {
    const { source } = await live();
    const stub = unreachable();
    source.end();
    await tick(0);
    const counted = await climb(stub, ladder);
    expect(counted).toStrictEqual(ladder.flatMap((_wait, index) => [index, index + 1]));
  });

  it("starts the ladder again once a message arrives", async () => {
    const { source, stub } = await live();
    source.end();
    await tick(second);
    await send(source, snapshot);
    expect(screen.getByText("live")).toBeTruthy();
    source.end();
    await tick(second);
    expect(reads(stub, changes)).toBe(thrice);
  });
});

describe("a silent or unseen stream", () => {
  it("is broken after 45 s without a byte, and a keep-alive is a byte", async () => {
    const { source } = await live();
    await tick(silence - 1);
    source.write(":\n\n");
    await tick(silence - 1);
    expect(screen.getByText("live")).toBeTruthy();
    await tick(1);
    expect(screen.getByText(staleNote)).toBeTruthy();
  });

  it("closes while the tab is hidden and reopens at once when it shows", async () => {
    const { stub } = await live();
    setVisibility("hidden");
    await tick(minute);
    expect(reads(stub, changes)).toBe(1);
    setVisibility("visible");
    await tick(0);
    expect(reads(stub, changes)).toBe(2);
  });
});

describe("a stream that is refused", () => {
  it("shows the refusal over the fleet it has, without a retry", async () => {
    const { source } = await live();
    stubFetch({ "GET /v1/fleet/changes": problem(forbidden, "not_admitted", "no"), "GET /v1/updates": "never" });
    source.end();
    await tick(second);
    expect(screen.getByRole("alert").textContent).toContain("Not an operator");
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    expect(screen.getByText("1 of 4")).toBeTruthy();
  });

  it("is reopened at once by Retry", async () => {
    const { source } = await live();
    const stub = unreachable();
    source.end();
    await tick(0);
    await act(() => screen.getByRole("button", { name: "Retry" }).click());
    expect(reads(stub, changes)).toBe(1);
  });
});

describe("the live and reconnecting states", () => {
  it("have no accessibility violation", async () => {
    const { source } = await live();
    vi.useRealTimers();
    expect(await violationsIn(document.body)).toStrictEqual([]);
    source.end();
    expect(await screen.findByText(staleNote)).toBeTruthy();
    expect(await violationsIn(document.body)).toStrictEqual([]);
  });
});

describe("a message of a kind the tab does not know", () => {
  it("reloads the page, and not again within a minute", async () => {
    sessionStorage.clear();
    const reload = vi.spyOn(globalThis.location, "reload").mockImplementation(() => undefined);
    const { source } = await live();
    await send(source, { kind: "weather" });
    await send(source, { kind: "weather" });
    expect(reload).toHaveBeenCalledTimes(1);
    vi.setSystemTime(Date.now() + minute);
    await send(source, { kind: "weather" });
    expect(reload).toHaveBeenCalledTimes(2);
    reload.mockRestore();
  });
});
