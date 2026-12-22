import type { VNode } from "preact";
import type { StatusBadgeProps, StatusKind } from "./types.ts";

const badgeClasses: Readonly<Record<StatusKind, string>> = {
  danger:
    "inline-flex items-center gap-badge-gap whitespace-nowrap rounded-full bg-status-danger-tint px-2 py-hairline font-medium text-caption text-status-danger",
  neutral:
    "inline-flex items-center gap-badge-gap whitespace-nowrap rounded-full bg-status-neutral-tint px-2 py-hairline font-medium text-caption text-status-neutral",
  ok: "inline-flex items-center gap-badge-gap whitespace-nowrap rounded-full bg-status-ok-tint px-2 py-hairline font-medium text-caption text-status-ok",
  warn: "inline-flex items-center gap-badge-gap whitespace-nowrap rounded-full bg-status-warn-tint px-2 py-hairline font-medium text-caption text-status-warn",
};

/** Status badge (Figma 1:80): a dot and a one-word label on the tint of its kind. */
export const StatusBadge = ({ kind, label }: StatusBadgeProps): VNode => (
  <span className={badgeClasses[kind]}>
    <span aria-hidden="true" className="size-2 shrink-0 rounded-full bg-current" />
    {label}
  </span>
);
