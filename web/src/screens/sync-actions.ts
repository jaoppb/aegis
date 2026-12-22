// What the screens do with a sync: which host rows say Syncing, and the banner of a failed one.
import type { Fleet } from "../api.ts";
import type { StatusBadgeProps } from "../components/types.ts";
import type { SyncRun } from "../state.ts";

/** The mapped hosts a fleet sync is about; an unmapped host has no agent to call. */
const mappedHosts = (fleet: Fleet): readonly string[] =>
  fleet.hosts.filter((host) => host.agent === "mapped").map((host) => host.host);

/** Whether `host` is in the sync that runs now. */
const isSyncingHost = (run: SyncRun | undefined, host: string): boolean =>
  run?.status === "running" && run.hosts.includes(host);

/** A host's badge: Syncing while the sync that runs now is about it, else its own. */
const statusWhileSyncing = (
  run: SyncRun | undefined,
  line: { readonly host: string; readonly status: StatusBadgeProps },
): StatusBadgeProps => {
  if (isSyncingHost(run, line.host)) {
    return { kind: "warn", label: "Syncing" };
  }
  return line.status;
};

/** The hosts whose sync failed in the last run, with the agent's reason. */
const failedHosts = (run: SyncRun | undefined): readonly { readonly host: string; readonly reason: string }[] =>
  (run?.answer?.hosts ?? []).flatMap((host) => {
    if (host.failure === null || host.failure === undefined) {
      return [];
    }
    return [{ host: host.host, reason: host.failure }];
  });

export { failedHosts, isSyncingHost, mappedHosts, statusWhileSyncing };
