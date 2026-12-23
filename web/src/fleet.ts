// What the screens show of GET /v1/fleet and GET /v1/updates: the rows of the components, with the
// words and badge kinds of DESIGN.md (colour means state, always with a word).
import type { Fleet, Schemas, Updates } from "./api.ts";
import type { EventEntryProps, HostRowProps, StackRowProps, StatusBadgeProps, StatusKind } from "./components/types.ts";
import { ageOf, attentionOf, durationOf, stacksOf } from "./format.ts";
import { servedLinks } from "./served.ts";

type Host = Schemas["HostStatus"];
type Stack = Schemas["StackStatus"];
type StackState = Schemas["StackState"];
type EventResult = Schemas["EventResult"];
type BumpKind = Schemas["BumpKind"];
type Drift = Schemas["Drifted"];

/** A host row without its Sync action, which the screen adds. */
type HostLine = Omit<HostRowProps, "onSync" | "syncing">;

/** A stack row with the place its View diff leads to, which the screen turns into an action. */
interface StackLine {
  readonly row: Omit<StackRowProps, "action">;
  readonly host: string;
  readonly stack: string;
}

const badge = (kind: StatusKind, label: string): StatusBadgeProps => ({ kind, label });

const stackBadges: Readonly<Record<StackState, StatusBadgeProps>> = {
  failed: badge("danger", "Failed"),
  invalid: badge("warn", "Invalid"),
  orphaned: badge("neutral", "Orphaned"),
  purged: badge("neutral", "Purged"),
  running: badge("ok", "Running"),
};

const eventBadges: Readonly<Record<EventResult, StatusBadgeProps>> = {
  failed: badge("danger", "Failed"),
  invalid: badge("warn", "Invalid"),
  orphaned: badge("neutral", "Orphaned"),
  purged: badge("neutral", "Purged"),
  running: badge("ok", "Running"),
  unanswered: badge("neutral", "Unanswered"),
};

/** The badge of a bump of the Image updates panel. */
const bumpBadge = (kind: BumpKind): StatusBadgeProps => {
  switch (kind) {
    case "commit_failed":
      return badge("danger", "Failed");
    case "merged":
      return badge("ok", "Merged");
    case "merging":
      return badge("warn", "Merging");
    default:
      return badge("warn", "Proposed");
  }
};

/** The stack name of a directory: "hosts/jao-server/web" is "web". */
const stackName = (directory: string): string => directory.slice(directory.lastIndexOf("/") + 1);

/** The host of a directory: "hosts/jao-server/web" is "jao-server". */
const hostOfDirectory = (directory: string): string => directory.split("/")[1] ?? "";

const isRunning = (stack: Stack): boolean => stack.state === "running";

/** What a converged host's detail says: all running, or how many stacks need attention. */
const healthOf = (stacks: readonly Stack[]): string => {
  const troubled = stacks.filter((stack) => !isRunning(stack)).length;
  if (troubled === 0) {
    return "All stacks running";
  }
  return attentionOf(troubled);
};

const failingOf = (host: Host): string | undefined => {
  const { confirmation } = host;
  if (typeof confirmation === "object") {
    return confirmation.failing;
  }
  return undefined;
};

type HostState = Pick<HostLine, "detail" | "status">;

/** The state of a host the controller does not hear from: no agent, a failing agent or no report yet. */
const silentState = (host: Host): HostState | undefined => {
  const failing = failingOf(host);
  if (host.agent === "unmapped") {
    return { detail: "The controller has no agent address for this host", status: badge("neutral", "No agent") };
  }
  if (failing !== undefined) {
    return { detail: `${failing}, retried every poll`, status: badge("danger", "Agent unreachable") };
  }
  if (host.report === null || host.report === undefined) {
    return { detail: "The host has not reported yet", status: badge("neutral", "No report") };
  }
  return undefined;
};

/** The state of a host that reported: converged, behind the target or waiting to confirm. */
const reportedState = (host: Host, report: Schemas["StatusReport"], target: string | undefined): HostState => {
  if (host.confirmation === "confirmed") {
    return { detail: healthOf(report.stacks), status: badge("ok", "Converged") };
  }
  if (target !== undefined && report.commit !== target) {
    return { detail: `Behind the target ${target}`, status: badge("warn", "Behind") };
  }
  return { detail: "Waiting for the host to confirm", status: badge("warn", "Pending") };
};

/** The badge and detail of a host, from its agent, confirmation and report. */
const hostState = (host: Host, target: string | undefined): HostState => {
  const report = host.report ?? undefined;
  const silent = silentState(host);
  if (silent !== undefined || report === undefined) {
    return silent ?? { detail: "The host has not reported yet", status: badge("neutral", "No report") };
  }
  return reportedState(host, report, target);
};

/** The row of a host. */
const hostLine = (host: Host, target: string | undefined): HostLine => {
  const report = host.report ?? undefined;
  return {
    ...hostState(host, target),
    commit: report?.commit ?? "no report",
    host: host.host,
    stacks: stacksOf(report?.stacks.length ?? 0),
    took: durationOf(report?.took_ms),
  };
};

const targetOf = (fleet: Fleet): string | undefined => fleet.target?.commit;

/** The rows of every host of the fleet. */
const hostLines = (fleet: Fleet): readonly HostLine[] => fleet.hosts.map((host) => hostLine(host, targetOf(fleet)));

/** `line` with the pages of its stack, unless the target rejects it. */
const withLinks = (fleet: Fleet, line: StackLine): StackLine => ({
  ...line,
  row: { ...line.row, links: servedLinks(fleet, line.row.directory) },
});

const reportedLine = (stack: Stack, commit: string): StackLine => {
  const detail = stack.details[0] ?? `Up since ${commit}`;
  return {
    host: hostOfDirectory(stack.directory),
    row: { detail, directory: stack.directory, status: stackBadges[stack.state] },
    stack: stackName(stack.directory),
  };
};

const rejectedLine = (stack: Stack): StackLine => ({
  host: hostOfDirectory(stack.directory),
  row: {
    detail: stack.details[0] ?? "The target commit rejects this stack",
    directory: stack.directory,
    status: badge("warn", "Rejected"),
  },
  stack: stackName(stack.directory),
});

const reportedStacks = (host: Host): readonly StackLine[] => {
  const report = host.report ?? undefined;
  if (report === undefined) {
    return [];
  }
  return report.stacks.map((stack) => reportedLine(stack, report.commit));
};

/** The rejected stacks of the target, of one host or of all of them. */
const rejectedStacks = (fleet: Fleet, host?: string): readonly StackLine[] =>
  (fleet.target?.rejected ?? []).map(rejectedLine).filter((line) => host === undefined || line.host === host);

/** Why a node keeps other tags than git declares; no other drift reason has an entry. */
const tagReasons: ReadonlyMap<Schemas["DriftReason"], string> = new Map([
  ["tags_not_allowed", "a tag is outside AEGIS_ENROLL_TAGS"],
  ["tags_not_applied", "Tailscale did not apply the tags, retried every poll"],
]);

const tagReason = (drift: Drift): string | undefined => tagReasons.get(drift.reason);

/** The nodes with other tags than git declares, of one host. */
const tagDrifts = (fleet: Fleet, host: string): readonly Drift[] =>
  (fleet.drift ?? []).filter((drift) => drift.host === host && tagReason(drift) !== undefined);

const tagLine = (directory: string, drifts: readonly Drift[]): StackLine => ({
  host: hostOfDirectory(directory),
  row: {
    detail: drifts.map((drift) => `${drift.node}: ${tagReason(drift)}`).join("; "),
    directory,
    status: badge("warn", "Tags drift"),
  },
  stack: stackName(directory),
});

/**
 * The reported stacks of a host, a running one with tag drift shown as that, then the drifted
 * stacks the host did not report. A stack that already needs attention keeps its own state.
 */
const withTagDrift = (fleet: Fleet, host: Host): readonly StackLine[] => {
  const drifts = tagDrifts(fleet, host.host);
  const of = (directory: string): readonly Drift[] => drifts.filter((drift) => drift.stack === directory);
  const reported = reportedStacks(host);
  const shown = reported.map((line) => {
    const own = of(line.row.directory);
    if (own.length > 0 && line.row.status.kind === "ok") {
      return tagLine(line.row.directory, own);
    }
    return line;
  });
  const listed = new Set(reported.map((line) => line.row.directory));
  const unlisted = new Set(drifts.map((drift) => drift.stack ?? "").filter((directory) => !listed.has(directory)));
  return [...shown, ...[...unlisted].map((directory) => tagLine(directory, of(directory)))];
};

/** The stacks that need attention across the fleet: failed, invalid or with tag drift, then rejected. */
const attentionLines = (fleet: Fleet): readonly StackLine[] => {
  const troubled = fleet.hosts
    .flatMap((host) => withTagDrift(fleet, host))
    .filter((line) => line.row.status.kind === "danger" || line.row.status.kind === "warn");
  return [...troubled.map((line) => withLinks(fleet, line)), ...rejectedStacks(fleet)];
};

/** The stacks of one host: what it reported or drifted, then what the target rejects of it. */
const hostStacks = (fleet: Fleet, host: Host): readonly StackLine[] => [
  ...withTagDrift(fleet, host).map((line) => withLinks(fleet, line)),
  ...rejectedStacks(fleet, host.host),
];

/** One event of a host as an Event entry, `elapsed` seconds after its age was true. */
const eventLine = (event: Schemas["EventStatus"], elapsed: number): EventEntryProps => ({
  age: ageOf(event.seconds_ago + elapsed),
  commit: event.commit ?? "-",
  duration: durationOf(event.took_ms),
  host: event.host,
  result: eventBadges[event.result],
  stack: event.stack ?? "-",
});

/** The recorded events of one host, newest first, `elapsed` seconds older than the fleet says. */
const hostEvents = (fleet: Fleet, host: string, elapsed: number): readonly EventEntryProps[] =>
  (fleet.events ?? []).filter((event) => event.host === host).map((event) => eventLine(event, elapsed));

/** The stack updates Aegis put into git, as stack rows of the Image updates panel. */
const updateLines = (fleet: Fleet, updates: Updates): readonly StackLine[] =>
  (updates.bumps ?? []).map((bump) =>
    withLinks(fleet, {
      host: bump.host,
      row: { detail: bump.detail, directory: `hosts/${bump.host}/${bump.stack}`, status: bumpBadge(bump.kind) },
      stack: bump.stack,
    }),
  );

/** The figures of the stat tiles. */
interface Figures {
  readonly converged: number;
  readonly hosts: number;
  readonly rejected: number;
  readonly refused: number;
}

const figuresOf = (fleet: Fleet): Figures => ({
  converged: fleet.hosts.filter((host) => host.confirmation === "confirmed").length,
  hosts: fleet.hosts.length,
  refused: (fleet.refusals ?? []).reduce((sum, refusal) => sum + refusal.times.count, 0),
  rejected: fleet.target?.rejected.length ?? 0,
});

export type { Figures, Host, HostLine, StackLine };
export {
  attentionLines,
  eventLine,
  figuresOf,
  hostEvents,
  hostLine,
  hostLines,
  hostStacks,
  stackName,
  tagDrifts,
  tagReason,
  targetOf,
  updateLines,
};
