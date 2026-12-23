// The fleet as GET /v1/fleet/changes pushes it: the last good one is kept while the stream is
// broken, a hidden tab holds no stream, and a sync or Retry reopens it at once.
import { useCallback, useEffect, useRef, useState } from "preact/hooks";
import type { Failure } from "./api.ts";
import { type Connection, openStream, type Sink } from "./connection.ts";
import { type Held, isFleetChange, merge } from "./merge.ts";
import { reloadOnce } from "./reload.ts";
import type { FleetView } from "./state.ts";

/** How many recent events of each host the dashboard asks for. */
const eventsPerHost = 10;

const changesPath = `/v1/fleet/changes?events=${eventsPerHost}`;

interface Live {
  readonly held: Held | undefined;
  readonly failure: Failure | undefined;
  readonly updatedAt: number | undefined;
}

const initial: Live = { failure: undefined, held: undefined, updatedAt: undefined };

const statusOf = (live: Live): FleetView["status"] => {
  if (live.held !== undefined) {
    return "ready";
  }
  if (live.failure !== undefined) {
    return "failed";
  }
  return "loading";
};

type Update = (change: (last: Live) => Live) => void;

/** `text` as JSON, or nothing when it is not. */
const parsed = (text: string): unknown => {
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
};

const sinkOf = (update: Update, heardAtRef: { current: number | undefined }): Sink => ({
  broken: (failure: Failure): void => update((last) => ({ ...last, failure, updatedAt: heardAtRef.current })),
  data: (text: string): void => {
    const change = parsed(text);
    const now = Date.now();
    if (!isFleetChange(change)) {
      reloadOnce(now);
      return;
    }
    update((last) => ({ failure: undefined, held: merge(last.held, change, now), updatedAt: now }));
  },
  heard: (): void => {
    heardAtRef.current = Date.now();
  },
});

/** Follow the fleet while the tab is visible; `retry` reopens the stream at once. */
const useStreamedFleet = (): FleetView => {
  const [live, setLive] = useState<Live>(initial);
  const heardAtRef = useRef<number>(undefined);
  const connectionRef = useRef<Connection>(undefined);
  useEffect(() => {
    const opened = openStream(changesPath, sinkOf(setLive, heardAtRef));
    connectionRef.current = opened;
    const watch = (): void => {
      if (document.visibilityState === "visible") {
        opened.reopen();
      } else {
        opened.close();
      }
    };
    watch();
    document.addEventListener("visibilitychange", watch);
    return (): void => {
      opened.close();
      document.removeEventListener("visibilitychange", watch);
    };
  }, []);
  const retry = useCallback((): void => connectionRef.current?.reopen(), []);
  return {
    at: live.held?.at,
    failure: live.failure,
    fleet: live.held?.fleet,
    isStale: live.held !== undefined && live.failure !== undefined,
    retry,
    status: statusOf(live),
    updatedAt: live.updatedAt,
  };
};

export { useStreamedFleet };
