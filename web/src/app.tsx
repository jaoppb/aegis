import type { VNode } from "preact";
import { useCallback, useEffect, useId, useState } from "preact/hooks";
import { AppHeader } from "./components/app-header.tsx";
import type { Section } from "./components/types.ts";
import { Providers } from "./providers.tsx";
import { type Route, routeOf } from "./route.ts";
import { EventsScreen } from "./screens/events.tsx";
import { HostScreen } from "./screens/host.tsx";
import { Overview } from "./screens/overview.tsx";
import { Missing } from "./screens/pending.tsx";
import { StackScreen } from "./screens/stack.tsx";
import { SyncScreen } from "./screens/sync.tsx";
import { type SyncRun, useFleet, useNavigation, useSyncing } from "./state.ts";
import { applyTheme, nextTheme, savedTheme, type Theme } from "./theme.ts";

const sectionOf = (route: Route): Section => {
  if (route.screen === "events") {
    return "events";
  }
  if (route.screen === "sync") {
    return "sync";
  }
  return "overview";
};

const Screen = ({ route }: { readonly route: Route }): VNode => {
  switch (route.screen) {
    case "overview":
      return <Overview />;
    case "host":
      return <HostScreen name={route.host} />;
    case "sync":
      return <SyncScreen />;
    case "events":
      return <EventsScreen />;
    case "stack":
      return <StackScreen host={route.host} stack={route.stack} />;
    default:
      return <Missing />;
  }
};

const isPlainClick = (event: MouseEvent): boolean =>
  event.button === 0 && !(event.metaKey || event.ctrlKey || event.shiftKey || event.altKey);

/** The path a click on a same-origin link leads to, which the dashboard moves to without a reload. */
const internalPath = (event: MouseEvent): string | undefined => {
  const { target } = event;
  if (!(isPlainClick(event) && target instanceof Element)) {
    return undefined;
  }
  const link = target.closest("a");
  const isAnchor = link?.getAttribute("href")?.startsWith("#") ?? false;
  if (link === null || isAnchor || link.origin !== globalThis.location.origin || link.target !== "") {
    return undefined;
  }
  return link.pathname;
};

/** Same-origin link clicks move the dashboard without reloading the page. */
const useLinkClicks = (navigate: (path: string) => void): void => {
  useEffect(() => {
    const follow = (event: MouseEvent): void => {
      const next = internalPath(event);
      if (next !== undefined) {
        event.preventDefault();
        navigate(next);
      }
    };
    document.addEventListener("click", follow);
    return (): void => document.removeEventListener("click", follow);
  }, [navigate]);
};

/** The theme, as the toggle cycles it and the page shows it. */
const useTheme = (): { readonly theme: Theme; readonly toggle: () => void } => {
  const [theme, setTheme] = useState<Theme>(() => savedTheme(localStorage));
  const toggle = useCallback((): void => {
    setTheme((current) => {
      const next = nextTheme[current];
      applyTheme(next, document.documentElement, localStorage);
      return next;
    });
  }, []);
  return { theme, toggle };
};

/** What the live region says of the last sync, so a screen reader hears it start and finish. */
const announcementOf = (run: SyncRun | undefined): string => {
  if (run === undefined) {
    return "";
  }
  if (run.status === "running") {
    return `Syncing ${run.hosts.join(", ")}`;
  }
  if (run.status === "failed") {
    return "The sync failed";
  }
  return "The sync finished";
};

/** The skip link, hidden until it has focus. */
const SkipLink = ({ target }: { readonly target: string }): VNode => (
  <a
    className="bg-bg-raised text-body text-text-primary outline-focus-ring sr-only rounded-sm px-4 py-2 focus:not-sr-only focus:absolute focus:top-2 focus:left-2 focus-visible:outline-2"
    href={`#${target}`}
  >
    Skip to content
  </a>
);

const Shell = (): VNode => {
  const { path, navigate } = useNavigation();
  const view = useFleet();
  const { theme, toggle } = useTheme();
  useLinkClicks(navigate);
  const route = routeOf(path);
  const target = view.fleet?.target?.commit;
  const header = { active: sectionOf(route), onToggleTheme: toggle, theme };
  const { run } = useSyncing();
  const contentId = useId();
  return (
    <div className="bg-bg-canvas text-body text-text-primary flex min-h-screen flex-col font-sans">
      <SkipLink target={contentId} />
      <AppHeader {...header} target={target} />
      <div aria-live="polite" className="sr-only" role="status">
        {announcementOf(run)}
      </div>
      <div className="outline-none" id={contentId} tabIndex={-1}>
        <Screen route={route} />
      </div>
    </div>
  );
};

/** The dashboard: the App header and the screen of the current route, over the shared state. */
export const App = (): VNode => (
  <Providers>
    <Shell />
  </Providers>
);
