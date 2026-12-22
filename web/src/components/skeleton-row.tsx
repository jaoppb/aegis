import type { VNode } from "preact";

/** Skeleton row (Figma 1:119): static grey bars on a row for the Loading state, no shimmer. */
export const SkeletonRow = (): VNode => (
  <div
    aria-hidden="true"
    className="h-header border-border-default bg-bg-surface flex items-center gap-4 overflow-hidden rounded-md border px-4"
  >
    <span className="w-col-180 bg-bg-raised h-3 shrink-0 rounded-sm" />
    <span className="w-col-90 bg-bg-raised h-3 shrink-0 rounded-sm" />
    <span className="w-col-70 bg-bg-raised h-3 shrink-0 rounded-sm" />
    <span className="w-col-70 bg-bg-raised h-3 shrink-0 rounded-sm" />
  </div>
);
