// The streams of the fleet's changes a test writes to.

/** The streams of the fleet's changes a test writes to: each request opens one. */
interface Feed {
  readonly open: (signal: AbortSignal | null | undefined) => Response;
  /** Write `text` to the newest stream. */
  readonly write: (text: string) => void;
  /** Send `change` as one event of the newest stream. */
  readonly send: (change: unknown) => void;
  /** Close the newest stream, as a controller that stops does. */
  readonly end: () => void;
}

type Controller = ReadableStreamDefaultController<Uint8Array>;

const bodyOf = (signal: AbortSignal | null | undefined, opened: (controller: Controller) => void): Response => {
  const body = new ReadableStream<Uint8Array>({
    start: (controller: Controller): void => {
      signal?.addEventListener("abort", () => controller.error(new DOMException("aborted", "AbortError")));
      opened(controller);
    },
  });
  return new Response(body, { headers: { "content-type": "text/event-stream" }, status: 200 });
};

/** A feed that sends nothing until the test writes to it. */
const feed = (): Feed => {
  let newest: Controller | undefined;
  const encoder = new TextEncoder();
  const write = (text: string): void => newest?.enqueue(encoder.encode(text));
  return {
    end: () => newest?.close(),
    open: (signal: AbortSignal | null | undefined): Response =>
      bodyOf(signal, (controller: Controller): void => {
        newest = controller;
      }),
    send: (change: unknown): void => write(`data: ${JSON.stringify(change)}\n\n`),
    write,
  };
};

/** A stream that sends the snapshot of `fleetBody` and stays open. */
const snapshotStream = (fleetBody: unknown, signal: AbortSignal | null | undefined): Response => {
  const encoder = new TextEncoder();
  const event = encoder.encode(`data: ${JSON.stringify({ fleet: fleetBody, kind: "snapshot" })}\n\n`);
  return bodyOf(signal, (controller) => controller.enqueue(event));
};

export type { Feed };
export { feed, snapshotStream };
