import type { VNode } from "preact";
import type { DiffLineKind, DiffPane, DiffViewProps } from "./types.ts";

const lineClasses: Readonly<Record<DiffLineKind, string>> = {
  added: "block bg-diff-add-bg px-4 py-hairline",
  generated: "block bg-diff-generated-bg px-4 py-hairline",
  removed: "block bg-diff-remove-bg px-4 py-hairline",
  same: "block px-4 py-hairline",
};

/** The words a screen reader hears for a line that is not in both panes; colour alone never says it. */
const lineWords: Readonly<Record<DiffLineKind, string>> = {
  added: "only in git: ",
  generated: "",
  removed: "only running: ",
  same: "",
};

const Pane = ({ pane }: { readonly pane: DiffPane }): VNode => (
  <section
    aria-label={pane.heading}
    className="border-border-default bg-bg-surface flex min-w-0 flex-1 flex-col overflow-hidden rounded-md border pb-2"
  >
    <h3 className="bg-bg-raised text-caption text-text-muted tracking-caps px-4 py-2 font-semibold uppercase">
      {pane.heading}
    </h3>
    <pre className="text-label text-text-primary overflow-x-auto font-mono">
      {pane.lines.map((line) => (
        <span className={lineClasses[line.kind]} key={line.number}>
          <span className="sr-only">{lineWords[line.kind]}</span>
          {line.text}
        </span>
      ))}
    </pre>
  </section>
);

/** Diff view (Figma 1:124): desired and running side by side (stacked on narrow), the override below. */
export const DiffView = ({ desired, running, override }: DiffViewProps): VNode => (
  <div className="flex flex-col gap-4">
    <div className="flex flex-col gap-4 md:flex-row md:items-start">
      <Pane pane={desired} />
      <Pane pane={running} />
    </div>
    <Pane pane={override} />
  </div>
);
