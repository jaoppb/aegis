// How a message of GET /v1/fleet/changes changes the fleet on screen: a snapshot replaces it, every
// other message replaces one part with the controller's current value.
import type { Fleet, Schemas } from "./api.ts";

type FleetChange = Schemas["FleetChange"];
type PartChange = Exclude<FleetChange, { kind: "snapshot" }>;

/** The fleet and when its ages were last true, in milliseconds. */
interface Held {
  readonly fleet: Fleet;
  readonly at: number;
}

const millisecondsPerSecond = 1000;

const kinds: Readonly<Record<FleetChange["kind"], true>> = {
  approvals: true,
  events: true,
  host: true,
  refusals: true,
  served: true,
  snapshot: true,
};

/** Whether `value` is a message of a kind this build knows. */
const isFleetChange = (value: unknown): value is FleetChange =>
  typeof value === "object" && value !== null && Object.hasOwn(kinds, String(Reflect.get(value, "kind")));

/** The `items` of other hosts and `next` for `host`, in the controller's order: by host name. */
const replaced = <Item extends { readonly host: string }>(
  items: readonly Item[],
  host: string,
  next: readonly Item[],
): Item[] =>
  [...items.filter((item) => item.host !== host), ...next].toSorted((left, right) => {
    if (left.host === right.host) {
      return 0;
    }
    if (left.host < right.host) {
      return -1;
    }
    return 1;
  });

type Event = Schemas["EventStatus"];
type Refused = Schemas["Refused"];

const olderEvent = (event: Event, seconds: number): Event => ({ ...event, seconds_ago: event.seconds_ago + seconds });

const olderRefusal = (refused: Refused, seconds: number): Refused => ({
  ...refused,
  times: { ...refused.times, seconds_ago: refused.times.seconds_ago + seconds },
});

/** `fleet` with every `seconds_ago` grown by `seconds`, so old parts age with the new ones. */
const aged = (fleet: Fleet, seconds: number): Fleet => ({
  ...fleet,
  events: (fleet.events ?? []).map((event) => olderEvent(event, seconds)),
  refusals: (fleet.refusals ?? []).map((refused) => olderRefusal(refused, seconds)),
});

const applied = (fleet: Fleet, change: PartChange): Fleet => {
  switch (change.kind) {
    case "host": {
      const { host } = change.status;
      return {
        ...fleet,
        drift: replaced(fleet.drift ?? [], host, change.drift),
        hosts: replaced(fleet.hosts, host, [change.status]),
      };
    }
    case "events":
      return { ...fleet, events: replaced(fleet.events ?? [], change.host, change.events) };
    case "refusals":
      return { ...fleet, refusals: change.refusals };
    case "approvals":
      return {
        ...fleet,
        approvals_unread: change.approvals_unread ?? null,
        pending_approvals: change.pending_approvals,
      };
    default:
      return { ...fleet, served: change.served };
  }
};

/** What the screen holds after `change` arrived at `now`; nothing is held before a snapshot. */
const merge = (held: Held | undefined, change: FleetChange, now: number): Held | undefined => {
  if (change.kind === "snapshot") {
    return { at: now, fleet: change.fleet };
  }
  if (held === undefined) {
    return undefined;
  }
  const seconds = Math.floor((now - held.at) / millisecondsPerSecond);
  // Keep the part of a second not yet counted.
  return { at: held.at + seconds * millisecondsPerSecond, fleet: applied(aged(held.fleet, seconds), change) };
};

export type { FleetChange, Held };
export { isFleetChange, merge };
