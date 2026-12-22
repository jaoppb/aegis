import type { VNode } from "preact";
import { nextTheme, type Theme } from "../theme.ts";

interface ThemeToggleProps {
  readonly theme: Theme;
  readonly onToggle: () => void;
}

/** The words of each theme, for the accessible name. */
const themeWords: Readonly<Record<Theme, string>> = {
  auto: "Auto (follows the system)",
  dark: "Dark",
  light: "Light",
};

/** The icon of each theme (Figma 18:32): a monitor, a moon or a sun. */
const icons: Readonly<Record<Theme, VNode>> = {
  auto: (
    <>
      <rect height="14" rx="2" width="20" x="2" y="3" />
      <path d="M8 21h8M12 17v4" />
    </>
  ),
  dark: <path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z" />,
  light: (
    <>
      <circle cx="12" cy="12" r="4" />
      <path d="M12 2v2M12 20v2m-7.07-17.07 1.41 1.41m11.32 11.32 1.41 1.41M2 12h2m16 0h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41" />
    </>
  ),
};

/** Theme toggle (Figma 18:32): a ghost icon button, Auto (monitor), Dark (moon) or Light (sun). */
export const ThemeToggle = ({ theme, onToggle }: ThemeToggleProps): VNode => {
  const label = `Theme: ${themeWords[theme]}. Switch to ${themeWords[nextTheme[theme]]}`;
  return (
    <button
      aria-label={label}
      className="size-control text-accent-text outline-focus-ring inline-flex shrink-0 items-center justify-center rounded-sm focus-visible:outline-2 focus-visible:outline-offset-2"
      onClick={onToggle}
      title={label}
      type="button"
    >
      <svg
        aria-hidden="true"
        fill="none"
        height="20"
        stroke="currentColor"
        strokeLinecap="round"
        strokeLinejoin="round"
        strokeWidth="2"
        viewBox="0 0 24 24"
        width="20"
      >
        {icons[theme]}
      </svg>
    </button>
  );
};
