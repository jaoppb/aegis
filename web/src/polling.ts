// Polling GET /v1/fleet every 15 s while the tab is visible (#32 Decision 8): a failed refetch keeps
// the last good answer and marks it stale, and a sync makes it refetch at once.
import { useCallback, useEffect, useState } from "preact/hooks";
import { type Failure, type Fleet, getFleet } from "./api.ts";
import type { FleetView } from "./state.ts";

/** How often the fleet is read while the tab is visible. */
const pollMilliseconds = 15_000;

/** How many recent events of each host the dashboard asks for. */
const eventsPerHost = 10;

interface Polled {
  readonly fleet: Fleet | undefined;
  readonly failure: Failure | undefined;
  readonly checkedAt: number | undefined;
  readonly isLoaded: boolean;
}

const initial: Polled = { checkedAt: undefined, failure: undefined, fleet: undefined, isLoaded: false };

const statusOf = (polled: Polled): FleetView["status"] => {
  if (polled.fleet !== undefined) {
    return "ready";
  }
  if (polled.isLoaded) {
    return "failed";
  }
  return "loading";
};

/** Read the fleet now, and again every 15 s while the tab is visible; `generation` forces a read. */
const usePolledFleet = (_generation: number): FleetView => {
  const [polled, setPolled] = useState<Polled>(initial);
  const read = useCallback(async (): Promise<void> => {
    const outcome = await getFleet(eventsPerHost);
    setPolled((last) => {
      if (outcome.ok) {
        return { checkedAt: Date.now(), failure: undefined, fleet: outcome.answer, isLoaded: true };
      }
      return { ...last, failure: outcome.failure, isLoaded: true };
    });
  }, []);
  useEffect(() => {
    let timer: ReturnType<typeof setInterval> | undefined;
    const schedule = (): void => {
      clearInterval(timer);
      timer = undefined;
      if (document.visibilityState === "visible") {
        void read();
        timer = setInterval(() => void read(), pollMilliseconds);
      }
    };
    schedule();
    document.addEventListener("visibilitychange", schedule);
    return (): void => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", schedule);
    };
  }, [read]);
  const retry = useCallback((): void => void read(), [read]);
  return {
    checkedAt: polled.checkedAt,
    failure: polled.failure,
    fleet: polled.fleet,
    isStale: polled.fleet !== undefined && polled.failure !== undefined,
    retry,
    status: statusOf(polled),
  };
};

export { pollMilliseconds, usePolledFleet };
