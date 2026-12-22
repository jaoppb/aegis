import type { VNode } from "preact";
import { headClasses, metaClasses, rowClasses } from "./row.ts";
import { StatusBadge } from "./status-badge.tsx";
import type { EventEntryProps } from "./types.ts";

/** The title of an entry on narrow: "host / stack", or the host alone for an event about no stack. */
const narrowTitle = (host: string, stack: string): string => {
  if (stack === "-") {
    return host;
  }
  return `${host} / ${stack}`;
};

/** Event entry (Figma 1:105): age, host, stack, result badge, commit and duration. */
export const EventEntry = ({ age, host, stack, result, commit, duration }: EventEntryProps): VNode => (
  <div className={rowClasses}>
    <div className={headClasses}>
      <span className="text-label text-text-primary md:w-col-320 truncate font-mono md:order-3 md:shrink-0">
        <span className="md:hidden">{narrowTitle(host, stack)}</span>
        <span className="hidden md:inline">{stack}</span>
      </span>
      <span className="md:w-col-180 shrink-0 md:order-4">
        <StatusBadge kind={result.kind} label={result.label} />
      </span>
    </div>
    <span className="h-line w-col-160 text-label text-text-muted leading-line hidden shrink-0 truncate md:order-1 md:block">
      {age}
    </span>
    <span className="h-line w-col-240 text-label text-text-primary leading-line hidden shrink-0 truncate font-mono md:order-2 md:block">
      {host}
    </span>
    <span className="h-line w-col-180 text-label text-text-muted leading-line hidden shrink-0 truncate font-mono md:order-5 md:block">
      {commit}
    </span>
    <span className="h-line text-label text-text-muted leading-line hidden min-w-0 flex-1 truncate md:order-6 md:block">
      {duration}
    </span>
    <span className={metaClasses}>{[age, commit, duration].join(" · ")}</span>
  </div>
);
