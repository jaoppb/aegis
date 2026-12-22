import type { VNode } from "preact";
import { useCallback, useId, useState } from "preact/hooks";
import type { Theme } from "../theme.ts";
import { Commit } from "./commit.tsx";
import { ThemeToggle } from "./theme-toggle.tsx";
import type { Section } from "./types.ts";

interface AppHeaderProps {
  readonly active: Section;
  readonly theme: Theme;
  readonly onToggleTheme: () => void;
  readonly target: string | undefined;
}

/** Whether the narrow navigation is disclosed. */
type Menu = "closed" | "open";

interface NavigationLink {
  readonly section: Section;
  readonly href: string;
  readonly label: string;
}

const links: readonly NavigationLink[] = [
  { href: "/", label: "Overview", section: "overview" },
  { href: "/events", label: "Events", section: "events" },
  { href: "/sync", label: "Sync", section: "sync" },
];

const navigationClasses: Readonly<Record<Menu, string>> = {
  closed: "order-last hidden w-full md:order-0 md:block md:w-auto md:shrink-0",
  open: "order-last block w-full md:order-0 md:w-auto md:shrink-0",
};

const toggled: Readonly<Record<Menu, Menu>> = { closed: "open", open: "closed" };

const NavigationItem = ({ link, active }: { readonly link: NavigationLink; readonly active: Section }): VNode => {
  if (link.section === active) {
    return (
      <a
        aria-current="page"
        className="text-accent-text text-body outline-focus-ring rounded-sm font-semibold focus-visible:outline-2"
        href={link.href}
      >
        {link.label}
      </a>
    );
  }
  return (
    <a
      className="text-body text-text-muted outline-focus-ring hover:text-text-primary rounded-sm font-medium focus-visible:outline-2"
      href={link.href}
    >
      {link.label}
    </a>
  );
};

/**
 * App header (Figma 1:159): brand, navigation with the active item in accent text, the target commit
 * and the theme toggle. On narrow it is brand, target, toggle and a Menu that discloses the navigation.
 */
export const AppHeader = ({ active, theme, onToggleTheme, target }: AppHeaderProps): VNode => {
  const [menu, setMenu] = useState<Menu>("closed");
  const navigationId = useId();
  const toggleMenu = useCallback((): void => setMenu((current) => toggled[current]), []);
  return (
    <header className="bg-bg-surface md:h-header flex flex-wrap items-center gap-x-2 px-4 py-3 md:flex-nowrap md:gap-5 md:px-5 md:py-0">
      <a
        className="text-subhead text-text-primary outline-focus-ring shrink-0 rounded-sm font-semibold focus-visible:outline-2"
        href="/"
      >
        Aegis
      </a>
      <nav aria-label="Sections" className={navigationClasses[menu]} id={navigationId}>
        <ul className="flex flex-col gap-2 py-2 md:flex-row md:gap-5 md:py-0">
          {links.map((link) => (
            <li key={link.section}>
              <NavigationItem active={active} link={link} />
            </li>
          ))}
        </ul>
      </nav>
      <div className="text-label text-text-muted flex min-w-0 flex-1 items-center justify-end gap-1">
        {target !== undefined && <Commit id={target} prefix="target " />}
      </div>
      <ThemeToggle onToggle={onToggleTheme} theme={theme} />
      <button
        aria-controls={navigationId}
        aria-expanded={menu === "open"}
        className="text-accent-text text-body outline-focus-ring shrink-0 rounded-sm px-2 py-1 font-medium focus-visible:outline-2 md:hidden"
        onClick={toggleMenu}
        type="button"
      >
        Menu
      </button>
    </header>
  );
};
