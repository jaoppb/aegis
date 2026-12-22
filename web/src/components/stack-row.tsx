import type { VNode } from "preact";
import { Button } from "./button.tsx";
import { actionClasses, detailClasses, headClasses, metaClasses, rowClasses } from "./row.ts";
import { StatusBadge } from "./status-badge.tsx";
import type { StackRowProps } from "./types.ts";

const Directory = ({ directory, href }: { readonly directory: string; readonly href: string | undefined }): VNode => {
  if (href === undefined) {
    return (
      <span className="text-label text-text-primary lg:w-col-380 truncate font-mono lg:shrink-0">{directory}</span>
    );
  }
  return (
    <a
      className="text-label text-text-primary outline-focus-ring lg:w-col-380 truncate rounded-sm font-mono hover:underline focus-visible:outline-2 lg:shrink-0"
      href={href}
    >
      {directory}
    </a>
  );
};

/** Stack row (Figma 1:98): stack directory (a link when `href` is given), badge, detail and an action. */
export const StackRow = ({ directory, href, status, detail, action }: StackRowProps): VNode => (
  <div className={rowClasses}>
    <div className={headClasses}>
      <Directory directory={directory} href={href} />
      <span className="lg:w-col-120 shrink-0">
        <StatusBadge kind={status.kind} label={status.label} />
      </span>
    </div>
    <span className={detailClasses}>{detail}</span>
    <span className={metaClasses}>{detail}</span>
    {action !== undefined && (
      <span className={actionClasses}>
        <Button label={`${action.label} of ${directory}`} onClick={action.onClick} variant="ghost">
          {action.label}
        </Button>
      </span>
    )}
  </div>
);
