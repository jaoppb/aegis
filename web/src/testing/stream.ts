// Driving the fleet's stream in a test under fake timers.
import { act } from "@testing-library/preact";
import { vi } from "vitest";
import type { EventPage } from "../api.ts";
import type { Feed } from "./feed.ts";
import type { stubFetch } from "./fixtures.ts";

/** Let `milliseconds` of fake time pass, and Preact render what it changed. */
const tick = async (milliseconds: number): Promise<void> => {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(milliseconds);
  });
};

/** Send `change` on the stream and render it. */
const send = async (source: Feed, change: unknown): Promise<void> => {
  source.send(change);
  await tick(0);
};

/** How many requests of `stub` were for a path that starts with `start`. */
const reads = (stub: ReturnType<typeof stubFetch>, start: string): number =>
  stub.mock.calls.filter(([path]) => String(path).startsWith(start)).length;

/** An event of jao-server that the first page of the history does not hold. */
const newEvent: EventPage["events"][number] = {
  commit: "b2c3d4e",
  host: "jao-server",
  result: "running",
  seconds_ago: 0,
  stack: "vaultwarden",
  took_ms: 1,
};

export { newEvent, reads, send, tick };
