import type { VNode } from "preact";
import { useCallback, useEffect, useState } from "preact/hooks";
import { type Failure, type Fleet, getDiff, type Outcome, type Schemas, type StackDiff } from "../api.ts";
import { Button } from "../components/button.tsx";
import { DiffView } from "../components/diff-view.tsx";
import { ErrorBanner } from "../components/error-banner.tsx";
import { SkeletonRow } from "../components/skeleton-row.tsx";
import { composePanes, isUnchanged, overridePane } from "../diff.ts";
import { bannerOf } from "../errors.ts";
import { tagDrifts, tagReason } from "../fleet.ts";
import { durationOf } from "../format.ts";
import { hostPath } from "../route.ts";
import { servedLinks } from "../served.ts";
import { finishedKey, isSyncing, useFleet, useNavigation, useSyncing } from "../state.ts";
import { CommitTile, EmptyCard, Page, Rows, SectionLabel, StatTile } from "./parts.tsx";
import { useVersion } from "./version.ts";

type Tone = "ok" | "plain" | "warn";

/** The State tile: a word, and a state colour only for a state. */
interface StateTile {
  readonly label: string;
  readonly tone: Tone;
}

/** What the screen read of the diff route. */
type Read =
  | { readonly status: "loading" }
  | { readonly status: "ready"; readonly diff: StackDiff }
  | { readonly status: "failed"; readonly failure: Failure };

/** The stack the screen is about. */
interface Place {
  readonly host: string;
  readonly stack: string;
}

const notFound = 404;

/** The State tile of a difference other than "same". */
const differenceTile = (kind: Schemas["DifferenceKind"]): StateTile => {
  switch (kind) {
    case "no_report":
      return { label: "No report", tone: "plain" };
    case "not_deployed":
      return { label: "Not deployed", tone: "warn" };
    case "purge_pending":
      return { label: "Purge pending", tone: "warn" };
    case "rejected":
      return { label: "Rejected", tone: "warn" };
    case "undeclared":
      return { label: "Undeclared", tone: "warn" };
    default:
      return { label: "Unexpected", tone: "warn" };
  }
};

const reportedTiles: Readonly<Record<Schemas["StackState"], StateTile>> = {
  failed: { label: "Failed", tone: "warn" },
  invalid: { label: "Invalid", tone: "warn" },
  orphaned: { label: "Orphaned", tone: "plain" },
  purged: { label: "Purged", tone: "plain" },
  running: { label: "Running", tone: "ok" },
};

const stateOf = (diff: StackDiff): StateTile => {
  const { kind, reported } = diff.difference;
  if (kind !== "same") {
    return differenceTile(kind);
  }
  return reportedTiles[reported ?? "running"];
};

/** The time of the stack's last reconcile, from the fleet's recent events of its host. */
const useLastRun = ({ host, stack }: Place): string => {
  const { fleet } = useFleet();
  const event = (fleet?.events ?? []).find((each) => each.host === host && each.stack === stack);
  return durationOf(event?.took_ms);
};

/** What a reading of the diff makes of the screen: a re-read that found no answer keeps the diff. */
const readOf = (last: Read, outcome: Outcome<StackDiff>): Read => {
  if (outcome.ok) {
    return { diff: outcome.answer, status: "ready" };
  }
  const isAnswer = outcome.failure.kind === "problem" && outcome.failure.status === notFound;
  if (last.status === "ready" && !isAnswer) {
    return last;
  }
  return { failure: outcome.failure, status: "failed" };
};

/** What makes the diff another one: the target commit, or what the stack's own host reports. */
const changeKey = (fleet: Fleet | undefined, host: string): string | undefined => {
  if (fleet === undefined) {
    return undefined;
  }
  const own = fleet.hosts.find((each) => each.host === host);
  return JSON.stringify([fleet.target?.commit, own?.report]);
};

/** What the screen shows and the version of the fleet it was asked for, so a late answer is dropped. */
interface Answered {
  readonly read: Read;
  readonly version: number;
}

const answeredAfter = (last: Answered, version: number, outcome: Outcome<StackDiff>): Answered => {
  if (version < last.version) {
    return last;
  }
  return { read: readOf(last.read, outcome), version };
};

/**
 * Read the diff when the screen mounts and each time the fleet says it changed, keeping what is on
 * screen until the answer arrives; the screen remounts it after a sync or a retry.
 */
const useDiff = ({ host, stack }: Place): Read => {
  const [answered, setAnswered] = useState<Answered>({ read: { status: "loading" }, version: 0 });
  const version = useVersion(changeKey(useFleet().fleet, host));
  useEffect(() => {
    const load = async (): Promise<void> => {
      const outcome = await getDiff(host, stack);
      setAnswered((last) => answeredAfter(last, version, outcome));
    };
    void load();
  }, [host, stack, version]);
  return answered.read;
};

const Trail = ({ host, stack }: Place): VNode => (
  <nav aria-label="Breadcrumb">
    <ol className="text-label text-text-muted flex gap-1">
      <li>
        <a className="outline-focus-ring rounded-sm hover:underline focus-visible:outline-2" href="/">
          Fleet
        </a>
      </li>
      <li aria-hidden="true">/</li>
      <li>
        <a className="outline-focus-ring rounded-sm hover:underline focus-visible:outline-2" href={hostPath(host)}>
          {host}
        </a>
      </li>
      <li aria-hidden="true">/</li>
      <li aria-current="page">{stack}</li>
    </ol>
  </nav>
);

const SyncStack = ({ host, stack }: Place): VNode => {
  const syncing = useSyncing();
  const { start } = syncing;
  const sync = useCallback((): void => void start({ host, kind: "stack", stack }, [host]), [start, host, stack]);
  return (
    <Button busy={isSyncing(syncing)} onClick={sync} variant="primary">
      Sync stack
    </Button>
  );
};

const isMissing = (failure: Failure, problem: string): boolean =>
  failure.kind === "problem" && failure.status === notFound && failure.problem === problem;

/** The banner of a diff that could not be read: a missing stack or host leads back, the rest retries. */
const DiffFailure = ({
  failure,
  place,
  retry,
}: {
  readonly failure: Failure;
  readonly place: Place;
  readonly retry: () => void;
}): VNode => {
  const { navigate } = useNavigation();
  const backToHost = useCallback((): void => navigate(hostPath(place.host)), [navigate, place.host]);
  const backToFleet = useCallback((): void => navigate("/"), [navigate]);
  if (isMissing(failure, "no_such_host")) {
    const explanation = `The controller has no agent for ${place.host} (404).`;
    return (
      <ErrorBanner
        action={{ label: "Back to fleet", onClick: backToFleet }}
        explanation={explanation}
        title="Host not found"
      />
    );
  }
  if (isMissing(failure, "no_such_stack")) {
    const explanation = `${place.host} has no stack called ${place.stack} (404). It may have been removed from git and taken down.`;
    return (
      <ErrorBanner
        action={{ label: "Back to host", onClick: backToHost }}
        explanation={explanation}
        title="Stack not found"
      />
    );
  }
  return <ErrorBanner {...bannerOf(failure, { label: "Retry", onClick: retry })} />;
};

const stackTagDrifts = (fleet: Fleet | undefined, host: string, stack: string): readonly Schemas["Drifted"][] => {
  if (fleet === undefined) {
    return [];
  }
  return tagDrifts(fleet, host).filter((drift) => drift.stack === `hosts/${host}/${stack}`);
};

/** The pages the running stack serves, each with the service it reaches. */
const ServedAt = ({ host, stack }: Place): VNode | null => {
  const { fleet } = useFleet();
  const links = servedLinks(fleet ?? { hosts: [] }, `hosts/${host}/${stack}`);
  if (links.length === 0) {
    return null;
  }
  return (
    <>
      <SectionLabel>Served at</SectionLabel>
      <ul aria-label="Served at" className="flex flex-col gap-2">
        {links.map((link) => (
          <li
            className="border-border-default bg-bg-surface flex flex-col gap-2 rounded-md border px-4 py-3 md:flex-row md:items-center md:gap-4"
            key={link.url}
          >
            <a
              aria-label={`Open ${link.address} in a new tab`}
              className="text-label text-accent-text outline-focus-ring md:w-col-380 min-w-0 rounded-sm font-mono wrap-anywhere hover:underline focus-visible:outline-2"
              href={link.url}
              rel="noopener noreferrer"
              target="_blank"
            >
              {link.address}
            </a>
            <span className="text-label text-text-muted min-w-0 wrap-break-word">{link.service}</span>
          </li>
        ))}
      </ul>
    </>
  );
};

/** The nodes of the stack whose devices have other tags than git declares, and why. */
const TagDriftList = ({ host, stack }: Place): VNode | null => {
  const { fleet } = useFleet();
  const drifts = stackTagDrifts(fleet, host, stack);
  if (drifts.length === 0) {
    return null;
  }
  return (
    <>
      <SectionLabel>Tags drift</SectionLabel>
      <ul aria-label="Tags drift" className="flex flex-col gap-2">
        {drifts.map((drift) => (
          <li
            className="border-border-default bg-bg-surface flex flex-col gap-1 rounded-md border p-4"
            key={drift.node}
          >
            <span className="text-label text-text-primary font-mono">{drift.node}</span>
            <span className="text-label text-text-muted wrap-break-word">
              Git says {(drift.declared ?? []).join(" ")}
            </span>
            <span className="text-label text-text-muted wrap-break-word">
              Device carries {(drift.actual ?? []).join(" ")}
            </span>
            <span className="text-label text-status-warn">{tagReason(drift)}</span>
          </li>
        ))}
      </ul>
    </>
  );
};

const DiffBody = ({ diff, place }: { readonly diff: StackDiff; readonly place: Place }): VNode => {
  const lastRun = useLastRun(place);
  const state = stateOf(diff);
  const { desired, running } = composePanes(diff, place.host);
  return (
    <>
      <div className="grid grid-cols-2 gap-2 md:grid-cols-3 md:gap-4">
        <StatTile label="State" tone={state.tone} value={state.label} />
        <CommitTile commit={diff.commits.target} />
        <StatTile label="Last run" tone="plain" value={lastRun} />
      </div>
      {diff.difference.details.length > 0 && (
        <ul className="text-label text-text-muted flex flex-col gap-1">
          {diff.difference.details.map((detail) => (
            <li key={detail}>{detail}</li>
          ))}
        </ul>
      )}
      <ServedAt {...place} />
      <TagDriftList {...place} />
      <SectionLabel>Desired vs running, with the rendered override</SectionLabel>
      <DiffView desired={desired} override={overridePane(diff)} running={running} />
    </>
  );
};

const Loading = ({ place }: { readonly place: Place }): VNode => (
  <Page title={place.stack} trail={<Trail {...place} />}>
    <SectionLabel>Desired vs running, with the rendered override</SectionLabel>
    <Rows>
      <SkeletonRow />
      <SkeletonRow />
      <SkeletonRow />
    </Rows>
  </Page>
);

const Unchanged = ({ place }: { readonly place: Place }): VNode => (
  <Page action={<SyncStack {...place} />} title={place.stack} trail={<Trail {...place} />}>
    <TagDriftList {...place} />
    <EmptyCard title="No differences">
      <p>The running stack matches git, and no override is generated for it (it declares no nodes).</p>
    </EmptyCard>
  </Page>
);

/** One reading of the diff and its screen; the parent remounts it to read again. */
const DiffReading = ({ place, retry }: { readonly place: Place; readonly retry: () => void }): VNode => {
  const read = useDiff(place);
  if (read.status === "loading") {
    return <Loading place={place} />;
  }
  if (read.status === "failed") {
    return (
      <Page title={place.stack} trail={<Trail {...place} />}>
        <DiffFailure failure={read.failure} place={place} retry={retry} />
      </Page>
    );
  }
  if (isUnchanged(read.diff)) {
    return <Unchanged place={place} />;
  }
  const subtitle = `hosts/${place.host}/${place.stack}`;
  return (
    <Page action={<SyncStack {...place} />} subtitle={subtitle} title={place.stack} trail={<Trail {...place} />}>
      <DiffBody diff={read.diff} place={place} />
    </Page>
  );
};

/** The Stack diff screen (Figma 9:1232): one stack's state, and desired against running with its override. */
const StackScreen = ({ host, stack }: Place): VNode => {
  const [attempt, setAttempt] = useState(0);
  const retry = useCallback((): void => setAttempt((last) => last + 1), []);
  const finished = finishedKey(useSyncing().run);
  return <DiffReading key={`${finished}:${attempt}`} place={{ host, stack }} retry={retry} />;
};

export { StackScreen };
