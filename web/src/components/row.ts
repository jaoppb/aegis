// The shared look of the dashboard's rows (Host row, Stack row, Event entry, Sync result row): a
// surface with a border, aligned columns on desktop and a two-line card on narrow (DESIGN.md Layout).
// Each column's full class string is written out in its component, so Tailwind sees every class.

/** The row itself: a bordered surface, columns from lg up, a card below. */
const rowClasses =
  "tabular-nums flex flex-col gap-2 rounded-md border border-border-default bg-bg-surface px-4 py-3 lg:flex-row lg:items-center lg:gap-4";

/** The narrow card's first line, the name and the badge; a plain part of the row from lg up. */
const headClasses = "flex min-w-0 items-center justify-between gap-2 lg:contents";

/** The flexible detail column, which takes the leftover width; hidden on narrow. */
const detailClasses = "hidden h-line min-w-0 flex-1 truncate text-label text-text-muted leading-line lg:block";

/** The narrow card's second line, the columns joined; hidden from lg up. */
const metaClasses = "truncate text-label text-text-muted lg:hidden";

/** A row's action: from lg up only; on narrow the row is a card and its name is the link (Figma). */
const actionClasses = "hidden shrink-0 lg:block";

export { actionClasses, detailClasses, headClasses, metaClasses, rowClasses };
