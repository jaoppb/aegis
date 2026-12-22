import type { VNode } from "preact";
import { useCallback, useEffect, useState } from "preact/hooks";

/** Where the last press of the copy button got. */
type Copy = "copied" | "failed" | "idle";

const announcements: Readonly<Record<Copy, string>> = { copied: "Copied", failed: "Copy failed", idle: "" };

/** The icon of each outcome (Figma 24:24): two sheets, or a check once copied. */
const copyIcon: VNode = (
  <>
    <rect height="8" rx="1.5" width="8" x="5.5" y="5.5" />
    <path d="M10.5 5.5V4A1.5 1.5 0 0 0 9 2.5H4A1.5 1.5 0 0 0 2.5 4v5A1.5 1.5 0 0 0 4 10.5h1.5" />
  </>
);
const icons: Readonly<Record<Copy, VNode>> = {
  copied: <path d="M3 8.5 6.5 12 13 4.5" />,
  failed: copyIcon,
  idle: copyIcon,
};

/** How long the outcome of a copy is shown. */
const shownFor = 2000;

const CopyButton = ({ text }: { readonly text: string }): VNode => {
  const [copy, setCopy] = useState<Copy>("idle");
  const press = useCallback(async (): Promise<void> => {
    try {
      await navigator.clipboard.writeText(text);
      setCopy("copied");
    } catch {
      setCopy("failed");
    }
  }, [text]);
  const onClick = useCallback((): void => void press(), [press]);
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    if (copy !== "idle") {
      timer = setTimeout(() => setCopy("idle"), shownFor);
    }
    return (): void => clearTimeout(timer);
  }, [copy]);
  return (
    <>
      <button
        aria-label="Copy commit id"
        className="text-accent-text outline-focus-ring inline-flex size-5 shrink-0 items-center justify-center rounded-sm focus-visible:outline-2"
        onClick={onClick}
        title="Copy commit id"
        type="button"
      >
        <svg
          aria-hidden="true"
          fill="none"
          height="16"
          stroke="currentColor"
          strokeLinecap="round"
          strokeLinejoin="round"
          strokeWidth="1.5"
          viewBox="0 0 16 16"
          width="16"
        >
          {icons[copy]}
        </svg>
      </button>
      <span aria-live="polite" className="sr-only">
        {announcements[copy]}
      </span>
    </>
  );
};

interface CommitProps {
  readonly id: string;
  /** Words shown before the id from tablet up, such as "target ". */
  readonly prefix?: string;
}

/**
 * A full commit id, cut with an ellipsis where its box ends, and the button that copies it (#380).
 * The parent is a flex row; the type is inherited from it.
 */
export const Commit = ({ id, prefix }: CommitProps): VNode => (
  <>
    <span className="min-w-0 truncate font-mono" title={id}>
      {prefix !== undefined && <span className="hidden md:inline">{prefix}</span>}
      {id}
    </span>
    <CopyButton text={id} />
  </>
);
