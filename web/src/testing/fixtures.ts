// The fleet of the Figma frames, and a fetch stub that answers the dashboard's requests from it.
import { vi } from "vitest";
import type { Fleet, SyncAnswer, Updates } from "../api.ts";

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

/** An answer of the stub: a JSON body with a status, one the test gives later, or no answer at all. */
type Answer =
  { readonly status: number; readonly body: unknown } | { readonly later: Promise<Response> } | "never" | "unreachable";

const json = (status: number, body: unknown): Response =>
  new Response(JSON.stringify(body), { headers: { "content-type": "application/json" }, status });

const ok = 200;
const notFound = 404;

/** Nothing to do: the executor of a promise that never settles. */
const keepWaiting = (): void => undefined;

/** A request that never answers. */
const never = async (): Promise<Response> => await new Promise<Response>(keepWaiting);

const problem = (status: number, kind: string, detail: string): Answer => ({ body: { detail, kind, status }, status });

/** Stub fetch: `answers` maps a request ("GET /v1/fleet") to its answer; anything else is a 404 problem. */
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
    if ("later" in answer) {
      return await answer.later;
    }
    return json(answer.status, answer.body);
  });
  vi.stubGlobal("fetch", stub);
  return stub;
};

/** The usual answers: the fleet, its updates and a sync. */
const fleetAnswers = (fleetBody: Fleet = fleet): Readonly<Record<string, Answer>> => ({
  "GET /v1/fleet": { body: fleetBody, status: ok },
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

export type { Answer };
export { emptyFleet, fleet, fleetAnswers, later, ok, problem, stubFetch, synced, updates };
