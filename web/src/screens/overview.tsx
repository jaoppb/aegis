import type { VNode } from "preact";
import { useCallback, useEffect, useState } from "preact/hooks";
import { type Fleet, getUpdates, type Updates } from "../api.ts";
import { secondsBetween, useNow } from "../clock.ts";
import { Button } from "../components/button.tsx";
import { ErrorBanner } from "../components/error-banner.tsx";
import { SkeletonRow } from "../components/skeleton-row.tsx";
import { StreamState } from "../components/stream-state.tsx";
import { bannerOf } from "../errors.ts";
import { attentionLines, type Figures, figuresOf, hostLines, targetOf, updateLines } from "../fleet.ts";
import { ageOf } from "../format.ts";
import { type FleetView, finishedKey, isSyncing, useFleet, useSyncing } from "../state.ts";
import { CommitTile, EmptyCard, Page, Rows, SectionLabel, StatTile } from "./parts.tsx";
import { HostLines, StackLines } from "./rows.tsx";
import { failedHosts, mappedHosts } from "./sync-actions.ts";

/** The guide to the repository layout, the next step from an empty fleet. */
const layoutDocs = "https://github.com/jaoppb/aegis/blob/main/docs/migrating-from-compose.md";

/** The updates on screen and the target commit they were read for. */
interface ReadUpdates {
  readonly target: string | undefined;
  readonly updates: Updates;
}

/** The Image updates panel's data: read when the panel mounts and when the target commit changes, hidden while unreadable. */
const useUpdates = (target: string | undefined): Updates => {
  const [read, setRead] = useState<ReadUpdates>({ target, updates: { services: [] } });
  useEffect(() => {
    const load = async (): Promise<void> => {
      const outcome = await getUpdates();
      if (outcome.ok) {
        setRead({ target, updates: outcome.answer });
      }
    };
    void load();
  }, [target]);
  return read.updates;
};

/** How current the fleet is: live, or how long ago a broken stream last told anything. */
const wordsOf = (view: FleetView, now: number): string => {
  if (!view.isStale) {
    return "live";
  }
  if (view.updatedAt === undefined || now === 0) {
    return "reconnecting";
  }
  return `reconnecting, last update ${ageOf(secondsBetween(view.updatedAt, now))}`;
};

/** The banner of a broken stream, over the fleet it last sent. */
const Stale = ({ view }: { readonly view: FleetView }): VNode | null => {
  if (view.failure === undefined) {
    return null;
  }
  return <ErrorBanner {...bannerOf(view.failure, { label: "Retry", onClick: view.retry })} />;
};

/** A tile's tone: the state colour when `isWell` says how things stand, plain otherwise. */
const toneOf = (isWell: boolean, good: "ok" | "plain"): "ok" | "plain" | "warn" => {
  if (isWell) {
    return good;
  }
  return "warn";
};

/** The target commit's tile, or a plain "none" before the controller has one. */
const Target = ({ commit }: { readonly commit: string | undefined }): VNode => {
  if (commit === undefined) {
    return <StatTile label="Target commit" tone="plain" value="none" />;
  }
  return <CommitTile commit={commit} />;
};

const Tiles = ({ figures, target }: { readonly figures: Figures; readonly target: string | undefined }): VNode => (
  <div className="grid grid-cols-2 gap-2 md:grid-cols-4 md:gap-4">
    <StatTile
      label="Hosts converged"
      tone={toneOf(figures.converged === figures.hosts, "ok")}
      value={`${figures.converged} of ${figures.hosts}`}
    />
    <Target commit={target} />
    <StatTile label="Rejected stacks" tone={toneOf(figures.rejected === 0, "plain")} value={String(figures.rejected)} />
    <StatTile label="Refused requests" tone={toneOf(figures.refused === 0, "plain")} value={String(figures.refused)} />
  </div>
);

/** The banners of the last sync: the request's failure, or each host it could not sync. */
const SyncFailures = (): VNode => {
  const { run } = useSyncing();
  if (run?.status === "failed" && run.failure !== undefined) {
    return <ErrorBanner {...bannerOf(run.failure)} />;
  }
  return (
    <>
      {failedHosts(run).map((failed) => (
        <ErrorBanner explanation={failed.reason} key={failed.host} title={`Sync of ${failed.host} failed`} />
      ))}
    </>
  );
};

const LoadingTiles = (): VNode => (
  <div aria-busy="true" className="grid grid-cols-2 gap-2 md:grid-cols-4 md:gap-4">
    <StatTile label="Hosts converged" tone="plain" value="—" />
    <StatTile label="Target commit" tone="plain" value="—" />
    <StatTile label="Rejected stacks" tone="plain" value="—" />
    <StatTile label="Refused requests" tone="plain" value="—" />
  </div>
);

const Loading = ({ action }: { readonly action: VNode }): VNode => (
  <Page action={action} title="Fleet">
    <LoadingTiles />
    <SectionLabel>Hosts</SectionLabel>
    <Rows>
      <SkeletonRow />
      <SkeletonRow />
      <SkeletonRow />
    </Rows>
  </Page>
);

const Empty = (): VNode => (
  <Page title="Fleet">
    <EmptyCard title="No hosts in the repository">
      <p>
        Add hosts/&lt;host&gt;/&lt;stack&gt;/compose.yaml to the followed branch and push. The controller picks it up at
        the next poll.
      </p>
      <a
        className="min-h-control border-border-strong bg-bg-raised text-body text-text-primary outline-focus-ring inline-flex items-center rounded-sm border px-4 py-2 font-medium focus-visible:outline-2"
        href={layoutDocs}
      >
        Read the layout docs
      </a>
    </EmptyCard>
  </Page>
);

const Failed = ({ view }: { readonly view: FleetView }): VNode => (
  <Page title="Fleet">
    {view.failure !== undefined && <ErrorBanner {...bannerOf(view.failure, { label: "Retry", onClick: view.retry })} />}
  </Page>
);

/** The panels below the hosts: the stacks that need attention and the image updates. */
const Panels = ({ fleet }: { readonly fleet: Fleet }): VNode => {
  const attention = attentionLines(fleet);
  const bumps = updateLines(fleet, useUpdates(targetOf(fleet)));
  return (
    <>
      {attention.length > 0 && <SectionLabel>Needs attention</SectionLabel>}
      {attention.length > 0 && <StackLines label="View diff" lines={attention} />}
      {bumps.length > 0 && <SectionLabel>Image updates</SectionLabel>}
      {bumps.length > 0 && <StackLines label="Review" lines={bumps} />}
    </>
  );
};

const SyncAll = ({ fleet }: { readonly fleet: Fleet | undefined }): VNode => {
  const syncing = useSyncing();
  const { start } = syncing;
  const syncAll = useCallback((): void => {
    if (fleet !== undefined) {
      void start({ kind: "fleet" }, mappedHosts(fleet));
    }
  }, [fleet, start]);
  return (
    <Button busy={isSyncing(syncing) || fleet === undefined} onClick={syncAll} variant="primary">
      Sync all
    </Button>
  );
};

/** The Overview of a fleet that has hosts. */
const FleetOverview = ({ fleet, view }: { readonly fleet: Fleet; readonly view: FleetView }): VNode => {
  const syncing = useSyncing();
  const now = useNow();
  return (
    <Page
      action={<SyncAll fleet={fleet} />}
      subtitle={
        <StreamState isLive={!view.isStale} target={targetOf(fleet) ?? "none yet"} words={wordsOf(view, now)} />
      }
      title="Fleet"
    >
      <Stale view={view} />
      <SyncFailures />
      <Tiles figures={figuresOf(fleet)} target={targetOf(fleet)} />
      <SectionLabel>Hosts</SectionLabel>
      <HostLines lines={hostLines(fleet)} />
      <Panels fleet={fleet} key={finishedKey(syncing.run)} />
    </Page>
  );
};

/** The Overview screen (Figma 9:218): is every host on the target commit, and what is wrong? */
const Overview = (): VNode => {
  const view = useFleet();
  if (view.status === "loading") {
    return <Loading action={<SyncAll fleet={undefined} />} />;
  }
  if (view.fleet === undefined) {
    return <Failed view={view} />;
  }
  if (view.fleet.hosts.length === 0) {
    return <Empty />;
  }
  return <FleetOverview fleet={view.fleet} view={view} />;
};

export { Overview };
