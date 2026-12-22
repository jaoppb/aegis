import type { VNode } from "preact";
import { useCallback, useEffect, useState } from "preact/hooks";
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
import { useFleet, useNavigation } from "./state.ts";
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
  if (link === null || link.origin !== globalThis.location.origin || link.target !== "") {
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

const Shell = (): VNode => {
  const { path, navigate } = useNavigation();
  const view = useFleet();
  const { theme, toggle } = useTheme();
  useLinkClicks(navigate);
  const route = routeOf(path);
  const target = view.fleet?.target?.commit;
  const header = { active: sectionOf(route), onToggleTheme: toggle, theme };
  return (
    <div className="bg-bg-canvas text-body text-text-primary flex min-h-screen flex-col font-sans">
      <AppHeader {...header} target={target} />
      <Screen route={route} />
    </div>
  );
};

/** The dashboard: the App header and the screen of the current route, over the shared state. */
export const App = (): VNode => (
  <Providers>
    <Shell />
  </Providers>
);
