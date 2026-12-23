import type { VNode } from "preact";
import { useCallback } from "preact/hooks";
import type { Fleet } from "../api.ts";
import { useElapsed } from "../clock.ts";
import { Button } from "../components/button.tsx";
import { ErrorBanner } from "../components/error-banner.tsx";
import { EventEntry } from "../components/event-entry.tsx";
import { SkeletonRow } from "../components/skeleton-row.tsx";
import { bannerOf } from "../errors.ts";
import { type Host, hostEvents, hostStacks } from "../fleet.ts";
import { durationOf } from "../format.ts";
import { type FleetView, isSyncing, useFleet, useNavigation, useSyncing } from "../state.ts";
import { EmptyCard, Page, Rows, SectionLabel } from "./parts.tsx";
import { StackLines } from "./rows.tsx";
import { failedHosts } from "./sync-actions.ts";

/** The breadcrumb back to the Overview. */
const Trail = ({ host }: { readonly host: string }): VNode => (
  <nav aria-label="Breadcrumb">
    <ol className="text-label text-text-muted flex gap-1">
      <li>
        <a className="outline-focus-ring rounded-sm hover:underline focus-visible:outline-2" href="/">
          Fleet
        </a>
      </li>
      <li aria-hidden="true">/</li>
      <li aria-current="page">{host}</li>
    </ol>
  </nav>
);

const subtitleOf = (host: Host): string => {
  const report = host.report ?? undefined;
  if (report === undefined) {
    return "no report yet · agent mapped";
  }
  return `reported ${report.commit} · ${durationOf(report.took_ms)} · agent mapped`;
};

const unmappedText =
  "The repository declares this host, but the controller has no agent address for it (404 on sync). Map the host in the controller's agent list.";

/** The banner of a host the screen cannot show: unknown, or without an agent. */
const Unavailable = ({ name, isUnmapped }: { readonly name: string; readonly isUnmapped: boolean }): VNode => {
  const { navigate } = useNavigation();
  const back = useCallback((): void => navigate("/"), [navigate]);
  const action = { label: "Back to fleet", onClick: back };
  if (isUnmapped) {
    return <ErrorBanner action={action} explanation={unmappedText} title={`No agent for ${name}`} />;
  }
  return (
    <ErrorBanner
      action={action}
      explanation="The target commit declares no host by this name. Running stacks are unaffected."
      title={`No host named ${name}`}
    />
  );
};

/** The banners of the last sync of this host. */
const HostFailures = ({ name }: { readonly name: string }): VNode => {
  const { run } = useSyncing();
  if (run?.status === "failed" && run.failure !== undefined && run.hosts.includes(name)) {
    return <ErrorBanner {...bannerOf(run.failure)} />;
  }
  return (
    <>
      {failedHosts(run)
        .filter((failed) => failed.host === name)
        .map((failed) => (
          <ErrorBanner explanation={failed.reason} key={failed.host} title={`Sync of ${failed.host} failed`} />
        ))}
    </>
  );
};

const Events = ({ fleet, name }: { readonly fleet: Fleet; readonly name: string }): VNode | null => {
  const events = hostEvents(fleet, name, useElapsed(useFleet().at));
  if (events.length === 0) {
    return null;
  }
  return (
    <>
      <SectionLabel>Recent events</SectionLabel>
      <Rows>
        {events.map((event) => (
          <EventEntry key={`${event.age}:${event.stack}:${event.result.label}`} {...event} />
        ))}
      </Rows>
    </>
  );
};

const HostBody = ({ fleet, host }: { readonly fleet: Fleet; readonly host: Host }): VNode => {
  const stacks = hostStacks(fleet, host);
  if (stacks.length === 0) {
    return (
      <EmptyCard title="No stacks on this host">
        <p>The repository has no hosts/{host.host}/&lt;stack&gt;/compose.yaml yet. Add a stack directory and push.</p>
      </EmptyCard>
    );
  }
  return (
    <>
      <SectionLabel>Stacks</SectionLabel>
      <StackLines label="View diff" lines={stacks} />
      <Events fleet={fleet} name={host.host} />
    </>
  );
};

const Loading = ({ name }: { readonly name: string }): VNode => (
  <Page title={name} trail={<Trail host={name} />}>
    <SectionLabel>Stacks</SectionLabel>
    <Rows>
      <SkeletonRow />
      <SkeletonRow />
      <SkeletonRow />
      <SkeletonRow />
    </Rows>
  </Page>
);

const SyncHost = ({ name }: { readonly name: string }): VNode => {
  const syncing = useSyncing();
  const { start } = syncing;
  const sync = useCallback((): void => void start({ host: name, kind: "host" }, [name]), [start, name]);
  return (
    <Button busy={isSyncing(syncing)} onClick={sync} variant="primary">
      Sync host
    </Button>
  );
};

/** The screen of a host the fleet could not be read for, or that it does not have an agent for. */
const Blocked = ({ name, view }: { readonly name: string; readonly view: FleetView }): VNode => {
  const host = view.fleet?.hosts.find((each) => each.host === name);
  const retry = { label: "Retry", onClick: view.retry };
  return (
    <Page title={name} trail={<Trail host={name} />}>
      {view.failure !== undefined && view.fleet === undefined && <ErrorBanner {...bannerOf(view.failure, retry)} />}
      {view.fleet !== undefined && <Unavailable isUnmapped={host !== undefined} name={name} />}
    </Page>
  );
};

/** The Host screen (Figma 9:833): one host's report, its stacks, its recent events and Sync host. */
const HostScreen = ({ name }: { readonly name: string }): VNode => {
  const view = useFleet();
  const host = view.fleet?.hosts.find((each) => each.host === name);
  if (view.status === "loading") {
    return <Loading name={name} />;
  }
  if (view.fleet === undefined || host === undefined || host.agent === "unmapped") {
    return <Blocked name={name} view={view} />;
  }
  return (
    <Page action={<SyncHost name={name} />} subtitle={subtitleOf(host)} title={name} trail={<Trail host={name} />}>
      <HostFailures name={name} />
      <HostBody fleet={view.fleet} host={host} />
    </Page>
  );
};

export { HostScreen };
