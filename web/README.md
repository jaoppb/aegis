# The Aegis dashboard

The web app the controller embeds and serves at `/` ([docs/controller.md](../docs/controller.md#dashboard)). It is a Preact 11 app built by Vite 8, with no Babel and no Preact preset: JSX goes through Vite's oxc transform (#349). It is styled with Tailwind v4 on the tokens of the Figma design ([DESIGN.md](../DESIGN.md)) and checked by TypeScript 7, the strict Biome profile and Vitest. The decisions are in #32.

## Commands

From the repository root, in the devShell:

| Command | What it does |
|---------|--------------|
| `just web-check` | `pnpm install`, `biome ci`, `tsc --noEmit`, the tokens check, `vitest run` and `vite build` (part of `just check`) |
| `just web-layout-check` | Playwright on the built dashboard at 390, 768 and 1440 px (`layout/`): no screen scrolls sideways and the commit stays in its box. A required CI job, not part of `just check` |
| `just web-nix-check` | Builds `.#aegis-web`, the files the packaged controller embeds (part of `just check`) |
| `pnpm --dir web dev` | The Vite dev server; a change reloads the page (no component hot reload) |
| `pnpm --dir web build` | Writes `web/dist`, which `AEGIS_DASHBOARD_DIST` can name for a controller build |
| `just api-types` | Writes `src/api/v1.d.ts` from `docs/openapi/controller-v1.json` |

`just web-nix-check` fails after a change to `pnpm-lock.yaml` until the pnpm hash in `flake.nix` is refreshed; the recipe's comment in the `justfile` says how. pnpm refuses a package published less than a day ago (`minimumReleaseAge`), so pin a version older than that.

## Tokens

Figma is the source of truth. `tokens/figma-variables.json` is a snapshot of the local variable collections of the Figma file: `Color` with its `Dark` and `Light` modes, `Spacing`, `Radius` and `Type size`. `pnpm --dir web tokens` generates `src/styles/tokens.css` from it:

- one custom property per colour, named after its variable (`bg/canvas` is `--bg-canvas`), dark by default and light under `prefers-color-scheme: light` or `data-theme="light"`;
- the Tailwind theme, so `bg-bg-canvas`, `text-text-primary`, `p-4` (`space/4`), `rounded-md` (`radius/md`) and `text-body` (`type/body`) are the Figma values.

To take a design change: change Figma first, read the collections again through the Figma MCP (`use_figma`, reading `figma.variables.getLocalVariableCollectionsAsync()` with every mode's value), write them into the snapshot, then run `pnpm --dir web tokens`. The `variable defs` tool of the MCP is not enough, because it lists only the variables a frame binds. The tests fail when `tokens.css` is stale or when the snapshot disagrees with DESIGN.md, which is then regenerated from Figma too.

## Components

`src/components/` holds one component per component of the Figma Components page (`1:47`), named after it and built from its design context:

- Status badge, Button, Host row, Stack row, Event entry and Error banner;
- Skeleton row, Diff view, App header, Sync result row, Theme toggle (`18:32`), Copy button (`24:24`, built into `commit.tsx`);
- Open control (`25:409`) and Links panel (`25:410`), both in `open-control.tsx`.

Their props are in `src/components/types.ts`.

- **Styling.** Classes come only from the theme: the tokens, and the fixed Figma dimensions in `src/styles/app.css` (`min-h-control`, `gap-badge-gap`, `h-line`, the `w-col-*` column widths). The strict Biome profile forbids arbitrary values and class strings built at runtime, so each variant is a full class string picked from a map. `p-4` and `h-5` are steps of the Figma spacing scale (`space/4` is 16px, `space/5` is 24px), not Tailwind's default 4px steps.
- **Rows.** A row is aligned columns from `lg` (1024px) up, and below it a card with a joined meta line: the fixed column widths do not fit a tablet (#380).
- **Theme.** `src/theme.ts` holds the theme the toggle picks: Auto follows `prefers-color-scheme`, while Dark and Light set `data-theme` on `<html>` and are saved in `localStorage`.
- **Tests.** Each component's tests render every variant and expect no axe violations (`src/test-axe.ts`).

## Screens

`src/screens/` holds the Overview, Host, Stack diff, Events and Sync screens, built from their Figma frames (DESIGN.md header). Each has Default, Empty, Loading and Error states at desktop and narrow widths.

- **Routes.** `src/route.ts` maps `/`, `/hosts/{host}`, `/hosts/{host}/stacks/{stack}`, `/events` and `/sync`, the paths the controller's shell serves `index.html` for. Same-origin link clicks move between screens without a reload (`history.pushState`), so the last sync result stays in memory.
- **Fleet.** `src/live.ts` follows `GET /v1/fleet/changes` while the tab is visible: `src/stream.ts` reads the server-sent events with `fetch`, `src/merge.ts` applies each message and `src/connection.ts` reopens a broken or silent (45 s) stream after 1, 2, 4, 8 and then every 15 s. A broken stream keeps the last fleet and says it is reconnecting; a message of a kind the tab does not know reloads the page (at most once a minute). `src/fleet.ts` turns the answer into the rows and the badge words of DESIGN.md, and `src/served.ts` gives a running stack the links of its served pages.
- **Syncs.** `src/providers.tsx` runs one sync at a time. While it runs, every sync button is disabled and the affected host rows say Syncing; the stream is reopened once every host has answered.
- **Stack diff.** `src/diff.ts` compares the desired and running compose texts line by line (longest common subsequence): a line only in git is added, a line only running is removed, each said in words to a screen reader. The override of each node sits below. The diff is read again once Sync stack answers, and when the pushed fleet shows a new target commit or a new report of its host; the old one stays until the answer arrives.
- **Events.** It reads the paged `GET /v1/events`: a first page of 50, a host select and a result select kept in the address (`?host=&result=`), and Load older events while there is a next cursor. The first page is read again when the fleet shows a newer event, or, once older pages are on screen, a `New events` button offers to.
- **Accessibility.** Each screen titles the tab, and focus moves to its heading after a move. A live region announces syncs, a skip link leads past the header, and every control has a visible focus ring. The `/impeccable audit` of #353 is recorded in that issue.
- **Errors.** `src/errors.ts` gives each cause its banner: unreachable, 403, 421, 409, 502, or the controller's own detail.
- **Tests.** Each screen's tests render the whole App at its path against a stubbed `fetch` (`src/testing/`), in every state, and expect no axe violations.

## API types

`src/api/v1.d.ts` comes from `openapi-typescript`, which needs TypeScript's JS compiler API. TypeScript 7 has none, so the generator is its own pnpm project, `tools/api-types`, on the side-by-side `@typescript/typescript6` package with its own lockfile (#360). `just api-types-check` fails when the committed file is not what it writes. When `openapi-typescript` supports TypeScript 7, delete `tools/api-types` and move the generator back here.
