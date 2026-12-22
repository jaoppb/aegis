import type { VNode } from "preact";
import { Button } from "./button.tsx";
import { detailClasses, headClasses, metaClasses, rowClasses } from "./row.ts";
import { StatusBadge } from "./status-badge.tsx";
import type { StackRowProps } from "./types.ts";

/** Stack row (Figma 1:98): stack directory, badge, the violation or failure text and an action. */
export const StackRow = ({ directory, status, detail, action }: StackRowProps): VNode => (
  <div className={rowClasses}>
    <div className={headClasses}>
      <span className="text-label text-text-primary md:w-col-380 truncate font-mono md:shrink-0">{directory}</span>
      <span className="md:w-col-120 shrink-0">
        <StatusBadge kind={status.kind} label={status.label} />
      </span>
    </div>
    <span className={detailClasses}>{detail}</span>
    <span className={metaClasses}>{detail}</span>
    {action !== undefined && (
      <Button label={`${action.label} of ${directory}`} onClick={action.onClick} variant="ghost">
        {action.label}
      </Button>
    )}
  </div>
);
