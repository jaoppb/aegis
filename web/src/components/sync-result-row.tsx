import type { VNode } from "preact";
import { detailClasses, headClasses, metaClasses, rowClasses } from "./row.ts";
import { StatusBadge } from "./status-badge.tsx";
import type { SyncResultRowProps } from "./types.ts";

/** Sync result row (Figma 1:166): host, Synced, Failed or Syncing badge, stacks, duration and summary. */
export const SyncResultRow = ({ host, result, stacks, duration, summary }: SyncResultRowProps): VNode => (
  <div className={rowClasses}>
    <div className={headClasses}>
      <span className="text-body text-text-primary lg:w-col-240 truncate font-semibold lg:shrink-0">{host}</span>
      <span className="lg:w-col-160 shrink-0">
        <StatusBadge kind={result.kind} label={result.label} />
      </span>
    </div>
    <span className="h-line w-col-140 text-label text-text-muted leading-line hidden shrink-0 truncate lg:block">
      {stacks}
    </span>
    <span className="h-line w-col-100 text-label text-text-muted leading-line hidden shrink-0 truncate lg:block">
      {duration}
    </span>
    <span className={detailClasses}>{summary}</span>
    <span className={metaClasses}>{[stacks, duration, summary].join(" · ")}</span>
  </div>
);
