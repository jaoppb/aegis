// One connection to GET /v1/fleet/changes: a fetch whose server-sent events are read by hand, so a
// refusal keeps its status (EventSource hides it). It ends when the stream does, when it is silent
// for too long or when its signal aborts, and says why.
import { type Failure, failureOf } from "./api.ts";

/** How long a stream may send nothing, not even a keep-alive, before it counts as broken. */
const silenceMilliseconds = 45_000;

const unreachable: Failure = { kind: "unreachable" };

/** What a connection tells: that bytes arrived, and the data of each event. */
interface Listener {
  readonly bytes: () => void;
  readonly data: (text: string) => void;
}

const dataPrefix = /^data: ?/u;

/** The data of one event: its data lines joined, or nothing for a comment. */
const dataOf = (frame: string): string =>
  frame
    .split("\n")
    .filter((line) => line.startsWith("data:"))
    .map((line) => line.replace(dataPrefix, ""))
    .join("\n");

/** Tell the events that `held` completes, and keep the rest. */
const told = (held: string, listener: Listener): string => {
  const frames = held.split("\n\n");
  const rest = frames.pop() ?? "";
  for (const frame of frames) {
    const data = dataOf(frame);
    if (data !== "") {
      listener.data(data);
    }
  }
  return rest;
};

/** Where the bytes of a stream go: each event is told as it completes. */
const eventsTo = (listener: Listener, alive: () => void): WritableStream<Uint8Array> => {
  const decoder = new TextDecoder();
  let held = "";
  return new WritableStream<Uint8Array>({
    write: (bytes: Uint8Array): void => {
      alive();
      listener.bytes();
      held = told(held + decoder.decode(bytes, { stream: true }), listener);
    },
  });
};

const connect = async (path: string, signal: AbortSignal, listener: Listener, alive: () => void): Promise<Failure> => {
  const response = await fetch(path, { headers: { accept: "text/event-stream" }, signal });
  if (!response.ok) {
    return await failureOf(response);
  }
  await response.body?.pipeTo(eventsTo(listener, alive), { signal });
  return unreachable;
};

/** Read the stream at `path` until it breaks, and say why. */
const follow = async (path: string, signal: AbortSignal, listener: Listener): Promise<Failure> => {
  const silenced = new AbortController();
  const abort = (): void => silenced.abort();
  signal.addEventListener("abort", abort, { once: true });
  let timer = setTimeout(abort, silenceMilliseconds);
  const alive = (): void => {
    clearTimeout(timer);
    timer = setTimeout(abort, silenceMilliseconds);
  };
  try {
    return await connect(path, silenced.signal, listener, alive);
  } catch {
    return unreachable;
  } finally {
    clearTimeout(timer);
    signal.removeEventListener("abort", abort);
  }
};

export type { Listener };
export { follow, silenceMilliseconds };
