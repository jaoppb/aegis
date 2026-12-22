import type { VNode } from "preact";
import { Button } from "./button.tsx";
import { detailClasses, headClasses, metaClasses, rowClasses } from "./row.ts";
import { StatusBadge } from "./status-badge.tsx";
import type { HostRowProps } from "./types.ts";

/** Host row (Figma 1:88): hostname, badge, reported commit, stack count, run time, detail and Sync. */
export const HostRow = ({
  host,
  status,
  commit,
  stacks,
  took,
  detail,
  onSync,
  syncing = false,
}: HostRowProps): VNode => (
  <div className={rowClasses}>
    <div className={headClasses}>
      <span className="text-body text-text-primary md:w-col-200 truncate font-semibold md:shrink-0">{host}</span>
      <span className="md:w-col-170 shrink-0">
        <StatusBadge kind={status.kind} label={status.label} />
      </span>
    </div>
    <span className="h-line w-col-100 text-label text-text-muted leading-line hidden shrink-0 truncate font-mono md:block">
      {commit}
    </span>
    <span className="h-line w-col-80 text-label text-text-muted leading-line hidden shrink-0 truncate md:block">
      {stacks}
    </span>
    <span className="h-line w-col-70 text-label text-text-muted leading-line hidden shrink-0 truncate md:block">
      {took}
    </span>
    <span className={detailClasses}>{detail}</span>
    <span className={metaClasses}>{[commit, stacks, took, detail].join(" · ")}</span>
    {onSync !== undefined && (
      <Button busy={syncing} label={`Sync ${host}`} onClick={onSync} variant="ghost">
        Sync
      </Button>
    )}
  </div>
);
