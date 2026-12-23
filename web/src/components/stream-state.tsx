import type { VNode } from "preact";

interface StreamStateProps {
  readonly target: string;
  readonly isLive: boolean;
  /** What the state says after its dot: "live", or how old a broken stream's fleet is. */
  readonly words: string;
}

const dotClasses: Readonly<Record<"live" | "stale", string>> = {
  live: "size-2 shrink-0 rounded-full bg-status-ok",
  stale: "size-2 shrink-0 rounded-full bg-status-warn",
};

const dotOf = (isLive: boolean): string => {
  if (isLive) {
    return dotClasses.live;
  }
  return dotClasses.stale;
};

/** The Overview's subtitle (Figma 9:218, 31:670): the target, and how current the fleet is. */
export const StreamState = ({ target, isLive, words }: StreamStateProps): VNode => (
  <span className="gap-x-badge-gap flex flex-wrap items-center">
    <span>target {target} ·</span>
    <span className="gap-badge-gap inline-flex items-center">
      <span aria-hidden="true" className={dotOf(isLive)} />
      <span>{words}</span>
    </span>
  </span>
);
