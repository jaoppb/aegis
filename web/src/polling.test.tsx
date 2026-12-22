import { act, screen } from "@testing-library/preact";
import { describe, expect, it, vi } from "vitest";
import { pollMilliseconds } from "./polling.ts";
import { fleet, stubFetch } from "./testing/fixtures.ts";
import { renderAt } from "./testing/render.tsx";

const staleNote = /could not refresh, retrying/u;
const hiddenPolls = 3;

const fleetCalls = (stub: ReturnType<typeof stubFetch>): number =>
  stub.mock.calls.filter(([path]) => String(path).startsWith("/v1/fleet")).length;

/** Let `milliseconds` of fake time pass, and Preact render what it changed. */
const tick = async (milliseconds: number): Promise<void> => {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(milliseconds);
  });
};

const setVisibility = (state: DocumentVisibilityState): void => {
  Object.defineProperty(document, "visibilityState", { configurable: true, value: state });
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
};

/** Render the Overview on a fleet that answers, under fake timers, once its first read is done. */
const polled = async (): Promise<ReturnType<typeof stubFetch>> => {
  vi.useFakeTimers();
  const stub = stubFetch({ "GET /v1/fleet": { body: fleet, status: 200 }, "GET /v1/updates": "never" });
  renderAt("/");
  await tick(0);
  return stub;
};

describe("the fleet polling", () => {
  it("reads the fleet again every 15 s while the tab is visible", async () => {
    const stub = await polled();
    await tick(pollMilliseconds);
    expect(fleetCalls(stub)).toBe(2);
    vi.useRealTimers();
  });

  it("stops while the tab is hidden and reads at once when it shows again", async () => {
    const stub = await polled();
    setVisibility("hidden");
    await tick(pollMilliseconds * hiddenPolls);
    expect(fleetCalls(stub)).toBe(1);
    setVisibility("visible");
    await tick(0);
    expect(fleetCalls(stub)).toBe(2);
    vi.useRealTimers();
  });

  it("keeps the last fleet and says it is stale when a refetch fails", async () => {
    await polled();
    stubFetch({ "GET /v1/fleet": "unreachable", "GET /v1/updates": "never" });
    await tick(pollMilliseconds);
    expect(screen.getByText(staleNote)).toBeTruthy();
    expect(screen.getByText("1 of 4")).toBeTruthy();
    vi.useRealTimers();
  });
});
