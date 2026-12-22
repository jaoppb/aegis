import type { ComponentChildren, VNode } from "preact";
import { useCallback, useEffect, useMemo, useState } from "preact/hooks";
import { type Failure, postSyncs, type SyncAnswer, type SyncScope } from "./api.ts";
import { usePolledFleet } from "./polling.ts";
import { FleetContext, type Navigation, NavigationContext, SyncContext, type SyncRun } from "./state.ts";

/** Where the reader is: the path, kept in step with the browser's history. */
const useHistory = (): Navigation => {
  const [path, setPath] = useState(globalThis.location.pathname);
  useEffect(() => {
    const follow = (): void => setPath(globalThis.location.pathname);
    globalThis.addEventListener("popstate", follow);
    return (): void => globalThis.removeEventListener("popstate", follow);
  }, []);
  const navigate = useCallback((next: string): void => {
    globalThis.history.pushState(null, "", next);
    setPath(next);
    globalThis.scrollTo(0, 0);
  }, []);
  return useMemo(() => ({ navigate, path }), [navigate, path]);
};

const running = (scope: SyncScope, hosts: readonly string[]): SyncRun => ({
  answer: undefined,
  failure: undefined,
  hosts,
  scope,
  startedAt: Date.now(),
  status: "running",
});

const finished = (run: SyncRun, answer: SyncAnswer | undefined, failure: Failure | undefined): SyncRun => {
  if (failure !== undefined) {
    return { ...run, failure, status: "failed" };
  }
  return { ...run, answer, status: "done" };
};

/** The last sync and how to start one; `refreshFleet` runs once a sync has answered, to read the fleet again. */
const useSyncRun = (refreshFleet: () => void): { readonly run: SyncRun | undefined; readonly start: SyncStart } => {
  const [run, setRun] = useState<SyncRun | undefined>(undefined);
  const isRunning = run?.status === "running";
  const start = useCallback(
    async (scope: SyncScope, hosts: readonly string[]): Promise<void> => {
      if (isRunning) {
        return;
      }
      const started = running(scope, hosts);
      setRun(started);
      const outcome = await postSyncs(scope);
      if (outcome.ok) {
        setRun(finished(started, outcome.answer, undefined));
      } else {
        setRun(finished(started, undefined, outcome.failure));
      }
      refreshFleet();
    },
    [isRunning, refreshFleet],
  );
  return { run, start };
};

type SyncStart = (scope: SyncScope, hosts: readonly string[]) => Promise<void>;

/** The App's shared state: the route, the polled fleet and the last sync, for every screen below. */
export const Providers = ({ children }: { readonly children: ComponentChildren }): VNode => {
  const history = useHistory();
  const fleet = usePolledFleet();
  const { run, start } = useSyncRun(fleet.retry);
  const syncing = useMemo(() => ({ run, start }), [run, start]);
  return (
    <NavigationContext.Provider value={history}>
      <FleetContext.Provider value={fleet}>
        <SyncContext.Provider value={syncing}>{children}</SyncContext.Provider>
      </FleetContext.Provider>
    </NavigationContext.Provider>
  );
};
