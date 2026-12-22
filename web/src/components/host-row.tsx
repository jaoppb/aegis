import type { VNode } from "preact";
import { Button } from "./button.tsx";
import { actionClasses, detailClasses, headClasses, metaClasses, rowClasses } from "./row.ts";
import { StatusBadge } from "./status-badge.tsx";
import type { HostRowProps } from "./types.ts";

const HostName = ({ host, href }: { readonly host: string; readonly href: string | undefined }): VNode => {
  if (href === undefined) {
    return <span className="text-body text-text-primary md:w-col-200 truncate font-semibold md:shrink-0">{host}</span>;
  }
  return (
    <a
      className="text-body text-text-primary outline-focus-ring md:w-col-200 truncate rounded-sm font-semibold hover:underline focus-visible:outline-2 md:shrink-0"
      href={href}
    >
      {host}
    </a>
  );
};

/** Host row (Figma 1:88): hostname (a link when `href` is given), badge, commit, stacks, run time, detail, Sync. */
export const HostRow = ({
  host,
  href,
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
      <HostName host={host} href={href} />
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
      <span className={actionClasses}>
        <Button busy={syncing} label={`Sync ${host}`} onClick={onSync} variant="ghost">
          Sync
        </Button>
      </span>
    )}
  </div>
);
