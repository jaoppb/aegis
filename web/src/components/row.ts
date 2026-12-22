// The shared look of the dashboard's rows (Host row, Stack row, Event entry, Sync result row): a
// surface with a border, aligned columns on desktop and a two-line card on narrow (DESIGN.md Layout).
// Each column's full class string is written out in its component, so Tailwind sees every class.

/** The row itself: a bordered surface, columns from md up, a card below. */
const rowClasses =
  "tabular-nums flex flex-col gap-2 rounded-md border border-border-default bg-bg-surface px-4 py-3 md:flex-row md:items-center md:gap-4";

/** The narrow card's first line, the name and the badge; a plain part of the row from md up. */
const headClasses = "flex min-w-0 items-center justify-between gap-2 md:contents";

/** The flexible detail column, which takes the leftover width; hidden on narrow. */
const detailClasses = "hidden h-line min-w-0 flex-1 truncate text-label text-text-muted leading-line md:block";

/** The narrow card's second line, the columns joined; hidden from md up. */
const metaClasses = "truncate text-label text-text-muted md:hidden";

/** A row's action: from md up only; on narrow the row is a card and its name is the link (Figma). */
const actionClasses = "hidden shrink-0 md:block";

export { actionClasses, detailClasses, headClasses, metaClasses, rowClasses };
