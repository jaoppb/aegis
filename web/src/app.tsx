import type { VNode } from "preact";
import { useCallback, useId, useState } from "preact/hooks";
import { AppHeader } from "./components/app-header.tsx";
import { applyTheme, nextTheme, savedTheme, type Theme } from "./theme.ts";

/** The dashboard: the App header, and until the screens arrive (#352, #353) a note pointing to the CLI. */
export const App = (): VNode => {
  const [theme, setTheme] = useState<Theme>(() => savedTheme(localStorage));
  const titleId = useId();
  const toggleTheme = useCallback((): void => {
    setTheme((current) => {
      const next = nextTheme[current];
      applyTheme(next, document.documentElement, localStorage);
      return next;
    });
  }, []);
  return (
    <div className="bg-bg-canvas text-body text-text-primary flex min-h-screen flex-col font-sans">
      <AppHeader active="overview" onToggleTheme={toggleTheme} theme={theme} />
      <main className="grid flex-1 place-items-center p-4">
        <section
          aria-labelledby={titleId}
          className="border-border-default bg-bg-surface max-w-lg rounded-md border p-6"
        >
          <h1 className="text-title mb-4 font-semibold" id={titleId}>
            Dashboard in progress
          </h1>
          <p>
            The web dashboard is being built. Until it arrives,{" "}
            <code className="text-label font-mono">aegis status</code> shows the fleet: the target commit, each host and
            stack, drift and events.
          </p>
        </section>
      </main>
    </div>
  );
};
