// Whether the pushed fleet holds an event the history on screen does not: ages are relative, so
// each event is placed in time from when its answer was read.
import type { Fleet, Schemas } from "../api.ts";

type Event = Schemas["EventStatus"];

/** What the screen filters the history by. */
interface Sieve {
  readonly host: string | undefined;
  readonly result: Schemas["EventResult"] | undefined;
}

/** The events on screen and when their ages were true. */
interface Page {
  readonly events: readonly Event[];
  readonly readAt: number;
}

/** How far apart two readings of one moment can fall: ages are whole seconds, sent over a network. */
const slackMilliseconds = 2000;
const millisecondsPerSecond = 1000;

const momentOf = (event: Event, readAt: number): number => readAt - event.seconds_ago * millisecondsPerSecond;

const isSame = (one: Event, other: Event): boolean =>
  one.host === other.host && one.stack === other.stack && one.result === other.result && one.commit === other.commit;

const isWanted = (event: Event, sieve: Sieve): boolean =>
  (sieve.host === undefined || event.host === sieve.host) &&
  (sieve.result === undefined || event.result === sieve.result);

/** The moment of the newest event of `fleet` that belongs above `page`, or nothing. */
const newestUnseen = (page: Page, fleet: Fleet, fleetAt: number, sieve: Sieve): number | undefined => {
  const [top] = page.events;
  let floor = Number.NEGATIVE_INFINITY;
  if (top !== undefined) {
    floor = momentOf(top, page.readAt) - slackMilliseconds;
  }
  const isShown = (event: Event, moment: number): boolean =>
    page.events.some(
      (each) => isSame(each, event) && Math.abs(momentOf(each, page.readAt) - moment) <= slackMilliseconds,
    );
  const unseen = (fleet.events ?? [])
    .filter((event) => isWanted(event, sieve))
    .map((event) => ({ event, moment: momentOf(event, fleetAt) }))
    .filter(({ event, moment }) => moment >= floor && !isShown(event, moment))
    .map(({ moment }) => moment);
  if (unseen.length === 0) {
    return undefined;
  }
  return Math.max(...unseen);
};

export type { Page, Sieve };
export { newestUnseen };
