// Keeping the stream of the fleet open: it reopens after 1, 2, 4, 8 and then every 15 s, at once
// when asked, and it is closed while nobody can see the tab.
import type { Failure } from "./api.ts";
import { follow } from "./stream.ts";

/** How long to wait before each reopening; the last one repeats. */
const firstDelay = 1000;
const longestDelay = 15_000;
const growth = 2;

const delayOf = (attempt: number): number => Math.min(firstDelay * growth ** attempt, longestDelay);

/** What a connection reports: a byte, a message's data, and why the stream broke. */
interface Sink {
  readonly heard: () => void;
  readonly data: (text: string) => void;
  readonly broken: (failure: Failure) => void;
}

/** A stream that stays open: `reopen` drops the one there is and opens another now. */
interface Connection {
  readonly reopen: () => void;
  readonly close: () => void;
}

const openStream = (path: string, sink: Sink): Connection => {
  let current: AbortController | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let attempt = 0;
  const close = (): void => {
    clearTimeout(timer);
    current?.abort();
    current = undefined;
  };
  const run = async (): Promise<void> => {
    const own = new AbortController();
    current = own;
    const failure = await follow(path, own.signal, {
      bytes: sink.heard,
      data: (text: string): void => {
        attempt = 0;
        sink.data(text);
      },
    });
    if (current !== own) {
      return;
    }
    sink.broken(failure);
    timer = setTimeout(() => void run(), delayOf(attempt));
    attempt += 1;
  };
  const reopen = (): void => {
    close();
    void run();
  };
  return { close, reopen };
};

export type { Connection, Sink };
export { openStream };
