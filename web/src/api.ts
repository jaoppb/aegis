// The controller's /v1 API as the dashboard reads it: same-origin requests, typed by the generated
// v1.d.ts, and every way a request can fail as a closed Failure.
import type { components } from "./api/v1.d.ts";

type Schemas = components["schemas"];
type Fleet = Schemas["ControllerStatus"];
type Updates = Schemas["UpdatesStatus"];
type SyncAnswer = Schemas["SyncResponse"];
type EventPage = Schemas["EventPage"];
type StackDiff = Schemas["StackDiff"];
type EventResult = Schemas["EventResult"];

/** Why a request gave no answer: the controller could not be reached, or it answered a problem. */
type Failure =
  | { readonly kind: "unreachable" }
  | { readonly kind: "problem"; readonly status: number; readonly problem: string; readonly detail: string };

/** What a request came to. */
type Outcome<Answer> =
  { readonly ok: true; readonly answer: Answer } | { readonly ok: false; readonly failure: Failure };

/** The scope of a sync: every host, one host, or one stack of a host. */
type SyncScope =
  | { readonly kind: "fleet" }
  | { readonly kind: "host"; readonly host: string }
  | { readonly kind: "stack"; readonly host: string; readonly stack: string };

const textField = (value: unknown, key: string): string => {
  if (typeof value !== "object" || value === null) {
    return "";
  }
  const found: unknown = Reflect.get(value, key);
  if (typeof found === "string") {
    return found;
  }
  return "";
};

/** The body of an answer, or nothing when it is not JSON. */
const bodyOf = async (response: Response): Promise<unknown> => {
  try {
    return await response.json();
  } catch {
    return undefined;
  }
};

/** The answer to a request, or nothing when the controller could not be reached. */
const send = async (path: string, init: RequestInit): Promise<Response | undefined> => {
  try {
    return await fetch(path, init);
  } catch {
    return undefined;
  }
};

/** The problem a failed answer carries, read loosely: a body that is no problem still fails. */
const failureOf = async (response: Response): Promise<Failure> => {
  const body = await bodyOf(response);
  return {
    detail: textField(body, "detail"),
    kind: "problem",
    problem: textField(body, "kind"),
    status: response.status,
  };
};

const request = async <Answer>(path: string, init: RequestInit): Promise<Outcome<Answer>> => {
  const sent = await send(path, init);
  if (sent === undefined) {
    return { failure: { kind: "unreachable" }, ok: false };
  }
  if (!sent.ok) {
    return { failure: await failureOf(sent), ok: false };
  }
  const answer: Answer = await sent.json();
  return { answer, ok: true };
};

const reading: RequestInit = { headers: { accept: "application/json" } };

/** GET /v1/fleet with the newest `events` events of each host. */
const getFleet = async (events: number): Promise<Outcome<Fleet>> =>
  await request<Fleet>(`/v1/fleet?events=${events}`, reading);

/** GET /v1/updates. */
const getUpdates = async (): Promise<Outcome<Updates>> => await request<Updates>("/v1/updates", reading);

const syncPath = (scope: SyncScope): string => {
  if (scope.kind === "fleet") {
    return "/v1/syncs";
  }
  return `/v1/hosts/${encodeURIComponent(scope.host)}/syncs`;
};

const syncBody = (scope: SyncScope): string => {
  if (scope.kind === "stack") {
    return JSON.stringify({ stack: scope.stack });
  }
  return "{}";
};

/** What the Events screen asks for: a page of `limit`, after `cursor`, of one host or result. */
interface EventQuery {
  readonly limit: number;
  readonly cursor: string | undefined;
  readonly host: string | undefined;
  readonly result: EventResult | undefined;
}

const eventSearch = (query: EventQuery): string => {
  const search = new URLSearchParams({ limit: String(query.limit) });
  const optional: readonly (readonly [string, string | undefined])[] = [
    ["cursor", query.cursor],
    ["host", query.host],
    ["result", query.result],
  ];
  for (const [key, value] of optional) {
    if (value !== undefined) {
      search.set(key, value);
    }
  }
  return search.toString();
};

/** GET /v1/events: one page of the history, newest first. */
const getEvents = async (query: EventQuery): Promise<Outcome<EventPage>> =>
  await request<EventPage>(`/v1/events?${eventSearch(query)}`, reading);

/** GET /v1/hosts/{host}/stacks/{stack}/diff: the stack's desired and running compose and its override. */
const getDiff = async (host: string, stack: string): Promise<Outcome<StackDiff>> =>
  await request<StackDiff>(`/v1/hosts/${encodeURIComponent(host)}/stacks/${encodeURIComponent(stack)}/diff`, reading);

/** POST a sync of `scope`; the answer comes once every host has answered. */
const postSyncs = async (scope: SyncScope): Promise<Outcome<SyncAnswer>> =>
  await request<SyncAnswer>(syncPath(scope), {
    body: syncBody(scope),
    headers: { accept: "application/json", "content-type": "application/json" },
    method: "POST",
  });

export type {
  EventPage,
  EventQuery,
  EventResult,
  Failure,
  Fleet,
  Outcome,
  Schemas,
  StackDiff,
  SyncAnswer,
  SyncScope,
  Updates,
};
export { getDiff, getEvents, getFleet, getUpdates, postSyncs };
