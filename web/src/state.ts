// The state the screens share: where the reader is, the fleet the controller pushes, and the last
// sync. Each is a Preact context, provided once by the App (providers.tsx).
import { createContext } from "preact";
import { useContext } from "preact/hooks";
import type { Failure, Fleet, SyncAnswer, SyncScope } from "./api.ts";

/** Where the reader is, and how to go elsewhere without reloading the page. */
interface Navigation {
  readonly path: string;
  readonly navigate: (path: string) => void;
  /** How many times the reader moved within the dashboard, 0 on the first page they opened. */
  readonly moves: number;
}

/** The pushed fleet: loading until the first message, then the last good one and whether it is stale. */
interface FleetView {
  readonly status: "failed" | "loading" | "ready";
  readonly fleet: Fleet | undefined;
  readonly failure: Failure | undefined;
  /** When the ages in the fleet were last true. */
  readonly at: number | undefined;
  /** When the stream last sent anything: how far a stale fleet can be trusted. */
  readonly updatedAt: number | undefined;
  readonly isStale: boolean;
  readonly retry: () => void;
}

/** A sync: its scope, the hosts it is about, and what came of it. */
interface SyncRun {
  readonly scope: SyncScope;
  readonly hosts: readonly string[];
  readonly startedAt: number;
  readonly status: "done" | "failed" | "running";
  readonly answer: SyncAnswer | undefined;
  readonly failure: Failure | undefined;
}

/** The last sync, and how to start one; only one runs at a time. */
interface Syncing {
  readonly run: SyncRun | undefined;
  readonly start: (scope: SyncScope, hosts: readonly string[]) => Promise<void>;
}

const NavigationContext = createContext<Navigation>({ moves: 0, navigate: () => undefined, path: "/" });

const FleetContext = createContext<FleetView>({
  at: undefined,
  failure: undefined,
  fleet: undefined,
  isStale: false,
  retry: () => undefined,
  status: "loading",
  updatedAt: undefined,
});

const SyncContext = createContext<Syncing>({ run: undefined, start: async () => await Promise.resolve() });

const useNavigation = (): Navigation => useContext(NavigationContext);
const useFleet = (): FleetView => useContext(FleetContext);
const useSyncing = (): Syncing => useContext(SyncContext);

/** The start time of the last sync that answered, 0 before any: a key that changes once a sync answers. */
const finishedKey = (run: SyncRun | undefined): number => {
  if (run === undefined || run.status === "running") {
    return 0;
  }
  return run.startedAt;
};

/** Whether a sync is running now, so every sync button is disabled. */
const isSyncing = (syncing: Syncing): boolean => syncing.run?.status === "running";

export type { FleetView, Navigation, Syncing, SyncRun };
export { FleetContext, finishedKey, isSyncing, NavigationContext, SyncContext, useFleet, useNavigation, useSyncing };
