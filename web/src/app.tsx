import type { VNode } from "preact";
import { useId } from "preact/hooks";

/** The dashboard. Until the screens arrive (#352, #353), it says so and points to the CLI. */
export const App = (): VNode => {
  const titleId = useId();
  return (
    <main className="bg-bg-canvas text-body text-text-primary grid min-h-screen place-items-center p-4 font-sans">
      <section aria-labelledby={titleId} className="border-border-default bg-bg-surface max-w-lg rounded-md border p-6">
        <p className="text-accent-text text-subhead mb-2 font-semibold">Aegis</p>
        <h1 className="text-title mb-4 font-semibold" id={titleId}>
          Dashboard in progress
        </h1>
        <p>
          The web dashboard is being built. Until it arrives, <code className="text-label font-mono">aegis status</code>{" "}
          shows the fleet: the target commit, each host and stack, drift and events.
        </p>
      </section>
    </main>
  );
};
