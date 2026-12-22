import type { VNode } from "preact";
import { EmptyCard, Page } from "./parts.tsx";

/** A screen that arrives later (#353): the Events history and a stack's diff point to the CLI for now. */
const Pending = ({ title, command }: { readonly title: string; readonly command: string }): VNode => (
  <Page title={title}>
    <EmptyCard title="Coming soon">
      <p>
        This screen is being built. Until it arrives, <code className="font-mono">{command}</code> shows the same.
      </p>
    </EmptyCard>
  </Page>
);

/** A path no screen has. */
const Missing = (): VNode => (
  <Page title="Not found">
    <EmptyCard title="No such page">
      <p>
        The dashboard has no page at this address.{" "}
        <a className="text-accent-text outline-focus-ring rounded-sm hover:underline focus-visible:outline-2" href="/">
          Go to the fleet
        </a>
      </p>
    </EmptyCard>
  </Page>
);

export { Missing, Pending };
