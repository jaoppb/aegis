import type { ComponentChildren, VNode } from "preact";
import { useEffect, useRef } from "preact/hooks";
import { Commit } from "../components/commit.tsx";
import { useNavigation } from "../state.ts";

/** The tone of a stat tile's value: a state colour only when it is about a state. */
type Tone = "ok" | "plain" | "warn";

const toneClasses: Readonly<Record<Tone, string>> = {
  ok: "font-semibold text-headline text-status-ok tabular-nums",
  plain: "font-semibold text-headline text-text-primary tabular-nums",
  warn: "font-semibold text-headline text-status-warn tabular-nums",
};

interface PageProps {
  readonly title: string;
  readonly subtitle?: ComponentChildren;
  readonly action?: ComponentChildren;
  readonly trail?: ComponentChildren;
  readonly children?: ComponentChildren;
}

/** The page's title in the tab, and focus on its heading after a move, so a screen reader hears where it is. */
const usePageHeading = (title: string): { readonly current: HTMLHeadingElement | null } => {
  const headingRef = useRef<HTMLHeadingElement>(null);
  const { moves } = useNavigation();
  useEffect(() => {
    document.title = `${title} · Aegis`;
  }, [title]);
  useEffect(() => {
    if (moves > 0) {
      headingRef.current?.focus();
    }
  }, [moves]);
  return headingRef;
};

/** A screen: its breadcrumb, title, subtitle and action, then its blocks 24px apart. */
const Page = ({ title, subtitle, action, trail, children }: PageProps): VNode => {
  const headingRef = usePageHeading(title);
  return (
    <main className="flex flex-col gap-5 p-4 md:p-6">
      {trail}
      <div className="flex flex-col gap-4 md:flex-row md:items-center">
        <div className="flex min-w-0 flex-1 flex-col gap-1">
          <h1
            className="text-text-primary text-title md:text-headline font-semibold outline-none"
            ref={headingRef}
            tabIndex={-1}
          >
            {title}
          </h1>
          {subtitle !== undefined && <p className="text-label text-text-muted font-mono">{subtitle}</p>}
        </div>
        {action !== undefined && <div className="self-start md:self-auto">{action}</div>}
      </div>
      {children}
    </main>
  );
};

/** A section's label: uppercase caption, muted. */
const SectionLabel = ({ children }: { readonly children: ComponentChildren }): VNode => (
  <h2 className="text-caption text-text-muted tracking-caps font-semibold uppercase">{children}</h2>
);

interface StatTileProps {
  readonly label: string;
  readonly value: string;
  readonly tone: Tone;
}

/** A stat tile of the Overview: its label above its value. */
const StatTile = ({ label, value, tone }: StatTileProps): VNode => (
  <div className="border-border-default bg-bg-surface flex flex-col gap-1 rounded-md border p-4">
    <span className="text-caption text-text-muted font-medium">{label}</span>
    <span className={toneClasses[tone]}>{value}</span>
  </div>
);

/** The "Target commit" tile: the full id in mono, smaller on a phone, and its copy button. */
const CommitTile = ({ commit }: { readonly commit: string }): VNode => (
  <div className="border-border-default bg-bg-surface flex min-w-0 flex-col gap-1 rounded-md border p-4">
    <span className="text-caption text-text-muted font-medium">Target commit</span>
    <div className="text-title text-text-primary md:text-headline flex min-w-0 items-center gap-1 font-semibold">
      <Commit id={commit} />
    </div>
  </div>
);

interface EmptyCardProps {
  readonly title: string;
  readonly children: ComponentChildren;
}

/** The dashed card of an empty state: what is missing and what to do next. */
const EmptyCard = ({ title, children }: EmptyCardProps): VNode => (
  <div className="border-border-default bg-bg-surface flex flex-col items-center gap-2 rounded-md border border-dashed px-4 py-7 text-center">
    <p className="text-text-primary text-title font-semibold">{title}</p>
    <div className="text-label text-text-muted flex max-w-lg flex-col items-center gap-3">{children}</div>
  </div>
);

/** A list of rows, 8px apart. */
const Rows = ({ children }: { readonly children: ComponentChildren }): VNode => (
  <div className="flex flex-col gap-2">{children}</div>
);

export { CommitTile, EmptyCard, Page, Rows, SectionLabel, StatTile };
