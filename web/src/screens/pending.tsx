import type { VNode } from "preact";
import { EmptyCard, Page } from "./parts.tsx";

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

export { Missing };
