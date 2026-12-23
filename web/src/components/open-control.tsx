import type { VNode } from "preact";
import { useCallback, useId, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { ServedLink } from "./types.ts";

interface OpenControlProps {
  /** The stack directory, which the accessible names say. */
  readonly directory: string;
  readonly links: readonly ServedLink[];
}

const controlClasses =
  "inline-flex min-h-control shrink-0 items-center justify-center gap-2 whitespace-nowrap rounded-sm px-4 py-2 font-medium text-accent-text text-body outline-focus-ring focus-visible:outline-2 focus-visible:outline-offset-2";

const linkClasses =
  "flex min-h-control items-center rounded-sm px-3 py-1 font-mono text-accent-text text-label outline-focus-ring wrap-anywhere hover:underline focus-visible:outline-2";

const nameOf = (directory: string, link: ServedLink): string => `Open ${directory} at ${link.address} in a new tab`;

const chevrons = { down: "M1 1l5 5 5-5", up: "M1 6l5-5 5 5" } as const;

const Chevron = ({ point }: { readonly point: keyof typeof chevrons }): VNode => (
  <svg aria-hidden="true" fill="none" height="7" stroke="currentColor" strokeWidth="1.5" viewBox="0 0 12 7" width="12">
    <path d={chevrons[point]} />
  </svg>
);

const pointOf = (isOpen: boolean): keyof typeof chevrons => {
  if (isOpen) {
    return "up";
  }
  return "down";
};

interface Panel {
  readonly boxRef: { readonly current: HTMLElement | null };
  readonly buttonRef: { readonly current: HTMLButtonElement | null };
  readonly close: () => void;
}

/**
 * While the panel is open, close it on a press outside its box, or on Escape, which gives the
 * focus back to its button.
 */
const useDismissal = (isOpen: boolean, { boxRef, buttonRef, close }: Panel): void => {
  // A layout effect: the listeners are there as soon as the panel is, before a key can follow the press.
  useLayoutEffect(() => {
    const press = (event: Event): void => {
      if (event.target instanceof Node && boxRef.current?.contains(event.target) !== true) {
        close();
      }
    };
    const key = (event: KeyboardEvent): void => {
      if (event.key === "Escape") {
        close();
        buttonRef.current?.focus();
      }
    };
    const stop = (): void => {
      document.removeEventListener("pointerdown", press);
      document.removeEventListener("keydown", key);
    };
    if (isOpen) {
      document.addEventListener("pointerdown", press);
      document.addEventListener("keydown", key);
    }
    return stop;
  }, [isOpen, boxRef, buttonRef, close]);
};

interface LinksProps extends OpenControlProps {
  readonly isOpen: boolean;
}

/** The Links panel (Figma 25:410), empty of anything while closed. */
const Links = ({ directory, links, isOpen }: LinksProps): VNode | null => {
  if (!isOpen) {
    return null;
  }
  return (
    <ul className="w-served-panel border-border-strong bg-bg-raised absolute top-full right-0 z-10 mt-1 flex flex-col rounded-md border p-2">
      {links.map((link) => (
        <li key={link.url}>
          <a
            aria-label={nameOf(directory, link)}
            className={linkClasses}
            href={link.url}
            rel="noopener noreferrer"
            target="_blank"
          >
            {link.address}
          </a>
        </li>
      ))}
    </ul>
  );
};

/** Several routes: a button that discloses the Links panel. */
const Disclosure = ({ directory, links }: OpenControlProps): VNode => {
  const [isOpen, setIsOpen] = useState<boolean>(false);
  const panelId = useId();
  const boxRef = useRef<HTMLSpanElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const close = useCallback((): void => setIsOpen(false), []);
  const toggle = useCallback((): void => setIsOpen((was) => !was), []);
  useDismissal(isOpen, { boxRef, buttonRef, close });
  return (
    <span className="relative inline-flex shrink-0" ref={boxRef}>
      <button
        aria-controls={panelId}
        aria-expanded={isOpen}
        aria-label={`Open ${directory}`}
        className={controlClasses}
        onClick={toggle}
        ref={buttonRef}
        type="button"
      >
        Open
        <Chevron point={pointOf(isOpen)} />
      </button>
      <span id={panelId}>
        <Links directory={directory} isOpen={isOpen} links={links} />
      </span>
    </span>
  );
};

/**
 * Open control (Figma 25:409): a plain link for one served route, a disclosure for several, and
 * nothing for none. Every page opens in a new tab.
 */
export const OpenControl = ({ directory, links }: OpenControlProps): VNode | null => {
  const [first, ...rest] = links;
  if (first === undefined) {
    return null;
  }
  if (rest.length > 0) {
    return <Disclosure directory={directory} links={links} />;
  }
  return (
    <a
      aria-label={nameOf(directory, first)}
      className={controlClasses}
      href={first.url}
      rel="noopener noreferrer"
      target="_blank"
    >
      Open
    </a>
  );
};
