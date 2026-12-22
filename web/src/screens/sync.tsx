import type { ComponentChildren, VNode } from "preact";
import { useCallback, useState } from "preact/hooks";
import type { Fleet, Schemas } from "../api.ts";
import { secondsBetween, useNow } from "../clock.ts";
import { Button } from "../components/button.tsx";
import { ErrorBanner } from "../components/error-banner.tsx";
import { Select } from "../components/select.tsx";
import { SyncResultRow } from "../components/sync-result-row.tsx";
import type { SyncResultRowProps } from "../components/types.ts";
import { bannerOf } from "../errors.ts";
import { stackName } from "../fleet.ts";
import { ageOf, attentionOf, durationOf, stacksOf } from "../format.ts";
import { isSyncing, type SyncRun, useFleet, useSyncing } from "../state.ts";
import { EmptyCard, Page, Rows, SectionLabel } from "./parts.tsx";
import { mappedHosts } from "./sync-actions.ts";

interface ScopeCardProps {
  readonly title: string;
  readonly text: string;
  readonly children: ComponentChildren;
}

/** A sync scope: what it does, then its selects and its button. */
const ScopeCard = ({ title, text, children }: ScopeCardProps): VNode => (
  <section aria-label={title} className="border-border-default bg-bg-surface flex flex-col gap-3 rounded-md border p-4">
    <h2 className="text-subhead text-text-primary font-semibold">{title}</h2>
    <p className="text-label text-text-muted">{text}</p>
    <div className="flex flex-wrap items-center gap-2">{children}</div>
  </section>
);

/** The stacks a host reported, by name, for the One stack select. */
const stacksOfHost = (fleet: Fleet | undefined, host: string): readonly string[] =>
  (fleet?.hosts.find((each) => each.host === host)?.report?.stacks ?? []).map((stack) => stackName(stack.directory));

/** The pick of a select: the chosen value while it is still an option, else the first option. */
const picked = (chosen: string, options: readonly string[]): string => {
  if (options.includes(chosen)) {
    return chosen;
  }
  return options[0] ?? "";
};

const summaryOf = (report: Schemas["StatusReport"]): string => {
  const troubled = report.stacks.filter((stack) => stack.state !== "running").length;
  if (troubled === 0) {
    return "All stacks running";
  }
  return attentionOf(troubled);
};

const syncedRow = (host: Schemas["HostSync"]): SyncResultRowProps => {
  const report = host.report ?? undefined;
  if (report === undefined) {
    const summary = host.failure ?? "The agent gave no report";
    return { duration: "-", host: host.host, result: { kind: "danger", label: "Failed" }, stacks: "-", summary };
  }
  return {
    duration: durationOf(report.took_ms),
    host: host.host,
    result: { kind: "ok", label: "Synced" },
    stacks: stacksOf(report.stacks.length),
    summary: summaryOf(report),
  };
};

const syncingRow = (host: string): SyncResultRowProps => ({
  duration: "-",
  host,
  result: { kind: "warn", label: "Syncing" },
  stacks: "-",
  summary: "Converging…",
});

const rowsOf = (run: SyncRun): readonly SyncResultRowProps[] => {
  if (run.status === "running") {
    return run.hosts.map(syncingRow);
  }
  return (run.answer?.hosts ?? []).map(syncedRow);
};

/** The Result panel: nothing yet, the hosts syncing, the failure of the request, or each host's result. */
const Result = ({ run, retry }: { readonly run: SyncRun | undefined; readonly retry: () => void }): VNode => {
  if (run === undefined) {
    return (
      <EmptyCard title="No sync run yet">
        <p>Choose a scope above. The result of each host appears here once every host has answered.</p>
      </EmptyCard>
    );
  }
  if (run.status === "failed" && run.failure !== undefined) {
    return <ErrorBanner {...bannerOf(run.failure, { label: "Try again", onClick: retry })} />;
  }
  return (
    <Rows>
      {rowsOf(run).map((row) => (
        <SyncResultRow key={row.host} {...row} />
      ))}
    </Rows>
  );
};

const AllHosts = ({ hosts, isBusy }: { readonly hosts: readonly string[]; readonly isBusy: boolean }): VNode => {
  const { start } = useSyncing();
  const sync = useCallback((): void => void start({ kind: "fleet" }, hosts), [start, hosts]);
  return (
    <ScopeCard text="Fetch the repository and converge every host." title="All hosts">
      <Button busy={isBusy} onClick={sync} variant="primary">
        Sync all
      </Button>
    </ScopeCard>
  );
};

const OneHost = ({ hosts, isBusy }: { readonly hosts: readonly string[]; readonly isBusy: boolean }): VNode => {
  const { start } = useSyncing();
  const [choice, setChoice] = useState("");
  const host = picked(choice, hosts);
  const sync = useCallback((): void => void start({ host, kind: "host" }, [host]), [start, host]);
  return (
    <ScopeCard text="Converge a single host, such as jao-server." title="One host">
      <Select busy={isBusy} label="Host to sync" onChange={setChoice} options={hosts} value={host} />
      <Button busy={isBusy || host === ""} onClick={sync} variant="secondary">
        Sync host
      </Button>
    </ScopeCard>
  );
};

const OneStack = ({ hosts, isBusy }: { readonly hosts: readonly string[]; readonly isBusy: boolean }): VNode => {
  const { start } = useSyncing();
  const view = useFleet();
  const [hostChoice, setHostChoice] = useState("");
  const [stackChoice, setStackChoice] = useState("");
  const host = picked(hostChoice, hosts);
  const stacks = stacksOfHost(view.fleet, host);
  const stack = picked(stackChoice, stacks);
  const sync = useCallback((): void => void start({ host, kind: "stack", stack }, [host]), [start, host, stack]);
  return (
    <ScopeCard text="Limit the sync to one stack of a host." title="One stack">
      <Select busy={isBusy} label="Host of the stack" onChange={setHostChoice} options={hosts} value={host} />
      <Select busy={isBusy} label="Stack to sync" onChange={setStackChoice} options={stacks} value={stack} />
      <Button busy={isBusy || stack === ""} onClick={sync} variant="secondary">
        Sync stack
      </Button>
    </ScopeCard>
  );
};

const lastRun = (run: SyncRun | undefined, now: number): { readonly subtitle?: string } => {
  if (run === undefined || now === 0) {
    return {};
  }
  return { subtitle: `last run ${ageOf(secondsBetween(run.startedAt, now))}` };
};

/** The Sync screen (Figma 9:2139): sync every host, one host or one stack, and the last result. */
const SyncScreen = (): VNode => {
  const view = useFleet();
  const syncing = useSyncing();
  const now = useNow();
  const { run, start } = syncing;
  const isBusy = isSyncing(syncing) || view.fleet === undefined;
  const hosts = mappedHosts(view.fleet ?? { hosts: [] });
  const retry = useCallback((): void => {
    if (run !== undefined) {
      void start(run.scope, run.hosts);
    }
  }, [run, start]);
  return (
    <Page title="Sync" {...lastRun(run, now)}>
      <div className="grid items-start gap-4 md:grid-cols-3">
        <AllHosts hosts={hosts} isBusy={isBusy} />
        <OneHost hosts={hosts} isBusy={isBusy} />
        <OneStack hosts={hosts} isBusy={isBusy} />
      </div>
      <SectionLabel>Result</SectionLabel>
      <Result retry={retry} run={run} />
    </Page>
  );
};

export { SyncScreen };
