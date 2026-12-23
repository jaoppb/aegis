// The fleet of the Figma frames, and a fetch stub that answers the dashboard's requests from it.
import { vi } from "vitest";
import type { EventPage, Fleet, StackDiff, SyncAnswer, Updates } from "../api.ts";
import { type Feed, snapshotStream } from "./feed.ts";

const changesPath = "/v1/fleet/changes";

const fleet: Fleet = {
  events: [
    { commit: "a1b2c3d", host: "jao-server", result: "running", seconds_ago: 120, stack: "vaultwarden", took_ms: 1200 },
    { commit: "a1b2c3d", host: "jao-server", result: "failed", seconds_ago: 130, stack: "sharefile", took_ms: 3400 },
    { commit: "9f8e7d6", host: "jao-server", result: "unanswered", seconds_ago: 840, stack: null, took_ms: null },
  ],
  hosts: [
    {
      agent: "mapped",
      confirmation: "confirmed",
      host: "jao-server",
      report: {
        commit: "a1b2c3d",
        host: "jao-server",
        stacks: [
          { details: [], directory: "hosts/jao-server/vaultwarden", state: "running" },
          {
            details: ["compose up failed: port 8080 in use"],
            directory: "hosts/jao-server/sharefile",
            state: "failed",
          },
        ],
        took_ms: 820,
      },
    },
    {
      agent: "mapped",
      confirmation: "pending",
      host: "nas-01",
      report: { commit: "9f8e7d6", host: "nas-01", stacks: [], took_ms: 1400 },
    },
    { agent: "mapped", confirmation: { failing: "Connection timed out" }, host: "edge-vps", report: null },
    { agent: "unmapped", confirmation: "pending", host: "lab-pi", report: null },
  ],
  refusals: [],
  target: {
    commit: "a1b2c3d",
    rejected: [
      { details: ["Bind mount ./data is not read-only"], directory: "hosts/jao-server/pihole", state: "invalid" },
    ],
  },
};

/** The fleet with two nodes left with other tags than git declares: one of a running stack. */
const taggedFleet: Fleet = {
  ...fleet,
  drift: [
    {
      actual: ["tag:web"],
      declared: ["tag:web", "tag:vaultwarden"],
      host: "jao-server",
      node: "vaultwarden",
      reason: "tags_not_allowed",
      stack: "hosts/jao-server/vaultwarden",
    },
    {
      actual: ["tag:app"],
      declared: ["tag:web"],
      host: "jao-server",
      node: "photos",
      reason: "tags_not_applied",
      stack: "hosts/jao-server/photos",
    },
  ],
};
const served = (stack: string, node: string, path: string): NonNullable<Fleet["served"]>[number] => ({
  host: "jao-server",
  node,
  path,
  service: path.slice(1) || node,
  stack: `hosts/jao-server/${stack}`,
  url: `https://${node}.example.ts.net${path}`,
});

/**
 * The fleet whose stacks serve pages: one route (vaultwarden, running), two on one node
 * (monitoring, running), one of a failed stack (sharefile); pihole serves none.
 */
const servedFleet: Fleet = {
  ...fleet,
  hosts: fleet.hosts.map((host) => {
    if (host.host !== "jao-server" || host.report === null || host.report === undefined) {
      return host;
    }
    const monitoring = { details: [], directory: "hosts/jao-server/monitoring", state: "running" as const };
    return { ...host, report: { ...host.report, stacks: [...host.report.stacks, monitoring] } };
  }),
  served: [
    served("vaultwarden", "vault", "/"),
    served("monitoring", "monitoring", "/grafana"),
    served("monitoring", "monitoring", "/prometheus"),
    served("sharefile", "files", "/"),
  ],
};
const emptyFleet: Fleet = { hosts: [], target: { commit: "a1b2c3d", rejected: [] } };

const updates: Updates = {
  bumps: [
    { detail: "Image 1.32.7 → 1.33.2, pull request open", host: "jao-server", kind: "proposed", stack: "vaultwarden" },
  ],
  services: [],
};

const synced: SyncAnswer = {
  hosts: [
    { failure: null, host: "jao-server", report: fleet.hosts[0]?.report ?? null },
    { failure: "Agent unreachable: connection timed out", host: "edge-vps", report: null },
  ],
};

/**
 * An answer of the stub: a JSON body with a status, one the test gives later, a stream the test
 * writes, or no answer at all. A 200 body for the fleet's changes is its snapshot, on a stream
 * that stays open.
 */
type Answer =
  | { readonly status: number; readonly body: unknown }
  | { readonly later: Promise<Response> }
  | { readonly feed: Feed }
  | "never"
  | "unreachable";

const json = (status: number, body: unknown): Response =>
  new Response(JSON.stringify(body), { headers: { "content-type": "application/json" }, status });

const ok = 200;
const notFound = 404;

/** Nothing to do: the executor of a promise that never settles. */
const keepWaiting = (): void => undefined;

/** A request that never answers. */
const never = async (): Promise<Response> => await new Promise<Response>(keepWaiting);

const problem = (status: number, kind: string, detail: string): Answer => ({ body: { detail, kind, status }, status });

/** The response an answer of JSON, a later one or a stream gives to a request of `path`. */
const respond = async (
  answer: Exclude<Answer, string>,
  path: string,
  signal: AbortSignal | null | undefined,
): Promise<Response> => {
  if ("later" in answer) {
    return await answer.later;
  }
  if ("feed" in answer) {
    return answer.feed.open(signal);
  }
  if (path === changesPath && answer.status === ok) {
    return snapshotStream(answer.body, signal);
  }
  return json(answer.status, answer.body);
};

/** Stub fetch: `answers` maps a request ("GET /v1/updates") to its answer; anything else is a 404 problem. */
const stubFetch = (answers: Readonly<Record<string, Answer>>): ReturnType<typeof vi.fn> => {
  const stub = vi.fn(async (input: string, init?: RequestInit): Promise<Response> => {
    const path = input.split("?")[0] ?? input;
    const answer = answers[`${init?.method ?? "GET"} ${path}`] ?? problem(notFound, "no_such_route", "no route");
    if (answer === "never") {
      return await never();
    }
    if (answer === "unreachable") {
      throw new TypeError("Failed to fetch");
    }
    return await respond(answer, path, init?.signal);
  });
  vi.stubGlobal("fetch", stub);
  return stub;
};

/** The usual answers: the fleet, its updates and a sync. */
const fleetAnswers = (fleetBody: Fleet = fleet): Readonly<Record<string, Answer>> => ({
  "GET /v1/fleet/changes": { body: fleetBody, status: ok },
  "GET /v1/updates": { body: updates, status: ok },
  "POST /v1/syncs": { body: synced, status: ok },
});

/** How a test gives an answer it held back. */
type Give = (status: number, body: unknown) => void;

/** An answer the test gives when it chooses, with `give`. */
const later = (): { readonly answer: Answer; readonly give: Give } => {
  const { promise, resolve }: PromiseWithResolvers<Response> = Promise.withResolvers<Response>();
  const give: Give = (status: number, body: unknown): void => resolve(json(status, body));
  return { answer: { later: promise }, give };
};

/** The diff of hosts/jao-server/vaultwarden: an image bump in git, and one node's override. */
const diff: StackDiff = {
  commits: { reported: "9f8e7d6", target: "a1b2c3d" },
  contents: {
    composes: {
      desired: { text: "services:\n  vaultwarden:\n    image: vaultwarden:1.33.2\n    restart: unless-stopped\n" },
      running: { text: "services:\n  vaultwarden:\n    image: vaultwarden:1.32.7\n    restart: unless-stopped\n" },
    },
    overrides: {
      nodes: [
        {
          caddyfile: "vault.example.ts.net {\n  reverse_proxy vaultwarden:80\n}\n",
          compose: "services:\n  ts-vault:\n    image: tailscale/tailscale:v1.80.0\n",
          node: "vault",
        },
      ],
      source: "placeholder",
      tailnet: "tailnet.ts.net",
    },
  },
  difference: { details: [], kind: "same", reported: "running" },
};

/** A diff with nothing to show: git and the host agree, and no node is declared. */
const sameDiff: StackDiff = {
  ...diff,
  contents: {
    composes: { desired: { text: "a: 1\n" }, running: { text: "a: 1\n" } },
    overrides: { nodes: [], source: "tailscale", tailnet: "t.ts.net" },
  },
};

/** A first page of events with an older page behind it, and that older page. */
const firstPage: EventPage = {
  events: [
    { commit: "a1b2c3d", host: "jao-server", result: "running", seconds_ago: 120, stack: "vaultwarden", took_ms: 1200 },
    { commit: "9f8e7d6", host: "edge-vps", result: "unanswered", seconds_ago: 840, stack: null, took_ms: null },
  ],
  next_cursor: "page-2",
};
/** A history with no event at all. */
const emptyPage: EventPage = { events: [], next_cursor: null };

const olderPage: EventPage = {
  events: [
    { commit: "7c6b5a4", host: "nas-01", result: "purged", seconds_ago: 10_800, stack: "scratch", took_ms: 1100 },
  ],
  next_cursor: null,
};

export type { Answer };
export {
  diff,
  emptyFleet,
  emptyPage,
  firstPage,
  fleet,
  fleetAnswers,
  later,
  ok,
  olderPage,
  problem,
  sameDiff,
  servedFleet,
  stubFetch,
  synced,
  taggedFleet,
  updates,
};
