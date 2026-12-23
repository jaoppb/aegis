---
name: Aegis dashboard
description: Dense, calm, dark-first operator console for GitOps-driven Docker Compose.
colors:
  bg-canvas: "#0f1115"
  bg-surface: "#161a21"
  bg-raised: "#1e232c"
  border-default: "#313947"
  border-strong: "#707b8d"
  text-primary: "#e8ebf1"
  text-muted: "#a6afbd"
  accent-solid: "#4f5bd5"
  accent-on-solid: "#ffffff"
  accent-text: "#a5b0ff"
  accent-tint: "#222749"
  focus-ring: "#a5b0ff"
  status-ok: "#4ade80"
  status-ok-tint: "#12281b"
  status-warn: "#fbbf24"
  status-warn-tint: "#2e2410"
  status-danger: "#ff8a8a"
  status-danger-tint: "#331619"
  status-neutral: "#a6afbd"
  status-neutral-tint: "#242a34"
  diff-add-bg: "#12281b"
  diff-remove-bg: "#331619"
  diff-generated-bg: "#222749"
typography:
  headline:
    fontFamily: "Inter, sans-serif"
    fontSize: "28px"
    fontWeight: 600
  title:
    fontFamily: "Inter, sans-serif"
    fontSize: "20px"
    fontWeight: 600
  subhead:
    fontFamily: "Inter, sans-serif"
    fontSize: "16px"
    fontWeight: 600
  body:
    fontFamily: "Inter, sans-serif"
    fontSize: "14px"
    fontWeight: 400
  label:
    fontFamily: "Inter, sans-serif"
    fontSize: "13px"
    fontWeight: 500
  caption:
    fontFamily: "Inter, sans-serif"
    fontSize: "12px"
    fontWeight: 500
  mono:
    fontFamily: "Roboto Mono, monospace"
    fontSize: "13px"
    fontWeight: 400
rounded:
  sm: "4px"
  md: "8px"
  full: "999px"
spacing:
  space-1: "4px"
  space-2: "8px"
  space-3: "12px"
  space-4: "16px"
  space-5: "24px"
  space-6: "32px"
  space-7: "48px"
components:
  button-primary:
    backgroundColor: "{colors.accent-solid}"
    textColor: "{colors.accent-on-solid}"
    rounded: "{rounded.sm}"
    padding: "8px 16px"
    height: "36px"
  button-secondary:
    backgroundColor: "{colors.bg-raised}"
    textColor: "{colors.text-primary}"
    rounded: "{rounded.sm}"
    padding: "8px 16px"
    height: "36px"
  button-ghost:
    textColor: "{colors.accent-text}"
    rounded: "{rounded.sm}"
    padding: "8px 16px"
    height: "36px"
  status-badge-ok:
    backgroundColor: "{colors.status-ok-tint}"
    textColor: "{colors.status-ok}"
    rounded: "{rounded.full}"
    padding: "2px 8px"
  status-badge-warn:
    backgroundColor: "{colors.status-warn-tint}"
    textColor: "{colors.status-warn}"
    rounded: "{rounded.full}"
    padding: "2px 8px"
  status-badge-danger:
    backgroundColor: "{colors.status-danger-tint}"
    textColor: "{colors.status-danger}"
    rounded: "{rounded.full}"
    padding: "2px 8px"
  status-badge-neutral:
    backgroundColor: "{colors.status-neutral-tint}"
    textColor: "{colors.status-neutral}"
    rounded: "{rounded.full}"
    padding: "2px 8px"
  row:
    backgroundColor: "{colors.bg-surface}"
    textColor: "{colors.text-primary}"
    rounded: "{rounded.md}"
    padding: "12px 16px"
  error-banner:
    backgroundColor: "{colors.status-danger-tint}"
    textColor: "{colors.text-primary}"
    rounded: "{rounded.md}"
    padding: "16px"
---

Figma: <https://www.figma.com/design/bKb1idKUUdLafIqePNwsXs> (file key `bKb1idKUUdLafIqePNwsXs`, "Aegis dashboard").

Figma is the source of truth. This file mirrors it: when they disagree, Figma wins and this file is regenerated (`impeccable document`, reading the variables and design context through the Figma MCP). The frontmatter values are the **Dark** mode of the `Color` variable collection; the **Light** mode is in [Colors](#colors). The web app (#32) takes its tokens from the Figma variables, not from this file.

**Figma node ids.** Node ids are stable within the file. A page id and the frame ids below open the matching frame in Figma (`?node-id=<id with : replaced by ->`).

| Page | Page id | Frames (desktop 1440, narrow 390) |
|------|---------|-----------------------------------|
| Components | `1:47` | `Status badge` `1:80`, `Button` `1:87`, `Host row` `1:88`, `Stack row` `1:98`, `Event entry` `1:105`, `Error banner` `1:113`, `Skeleton row` `1:119`, `Diff view` `1:124`, `App header` `1:159`, `Sync result row` `1:166`, `Theme toggle` `18:32` (`State=Auto` `18:13`, `State=Dark` `18:18`, `State=Light` `18:21`), `Select` `21:17`, `Copy button` `24:24` (`State=Idle` `24:17`, `State=Copied` `24:21`), `Open control` `25:409` (`State=Link` `25:401`, `State=Collapsed` `25:403`, `State=Expanded` `25:406`), `Links panel` `25:410` |
| Overview | `1:48` | Default `9:218` / `9:328`, Empty `9:402` / `9:420`, Loading `9:435` / `9:480`, Error `9:522` / `9:541`, Default light `9:557`, Error 403 `9:652`, Error 421 `9:671`, Default light narrow `31:602`, Reconnecting `31:670` / `31:731`, Reconnecting light `31:812` / `31:873` |
| Host | `1:49` | Default `9:833` / `9:928`, Empty `9:995` / `9:1014`, Loading `9:1030` / `9:1066`, Error `9:1099` / `9:1119`, Open links `25:608` / `25:719` |
| Stack diff | `1:50` | Default `9:1232` / `9:1295`, Empty `9:1390` / `9:1409`, Loading `9:1425` / `9:1456`, Error `9:1484` / `9:1504` |
| Events | `1:51` | Default `9:1697` / `9:1806`, Empty `9:1878` / `9:1896`, Loading `9:1911` / `9:1955`, Error `9:1996` / `9:2015`, New events `31:1137` / `31:1371`, New events light `31:1254` / `31:1460` |
| Sync | `1:52` | Default `9:2139` / `9:2194`, Empty `9:2244` / `9:2277`, Loading `9:2307` / `9:2365`, Error `9:2414` / `9:2450` |

The Figma variable collections are `Color` (modes Dark and Light), `Spacing`, `Radius` and `Type size`.

## Overview

The dashboard is an Operate-mode surface for one self-hosting operator on a tailnet (see `PRODUCT.md`: one operator, no roles, the tailnet is the perimeter). It answers one question at a glance, "is every host on the target commit, and what is wrong?", then lets the operator drill host, stack, diff and events, and trigger a sync.

- **Dense and calm.** Ops-tool density, neutral surfaces, one accent, no decoration. Dark first, with a light theme of the same structure.
- **Colour means state.** Green, amber, red and grey appear only for state (converged, pending or rejected, failed, unknown). The indigo accent marks the primary action, the active navigation item and focus.
- **Mono for machine text.** Commits, paths, stack directories and `who / what` lines are monospace; prose and labels are Inter.
- **No login screen.** Identity comes from Tailscale. The controller serves the dashboard on its own origin and a browser is a plain operator. Errors that can happen instead: `403` (not an operator), `421` (the request's Host is not the controller's own name) and an unreachable controller.

### Screens

| Screen | Purpose | API it reads or calls |
|--------|---------|-----------------------|
| Overview | Fleet convergence: target commit, hosts with their state, stacks that need attention (failed, rejected), image updates as a secondary panel, and stat tiles (hosts converged, target commit, rejected stacks, refused requests). | `GET /v1/fleet`, `GET /v1/updates` |
| Host | One host: reported commit, last run time, agent mapped, its stacks, recent events, and a `Sync host` action. | `GET /v1/fleet`, `POST /v1/hosts/{host}/syncs` |
| Stack diff | One stack: state, target commit, last run, the pages it serves (`Served at`), and desired (git) against running compose side by side plus the override Aegis renders (tailscale sidecar and Caddy). | `GET /v1/hosts/{host}/stacks/{stack}/diff`, `GET /v1/fleet`, `POST /v1/hosts/{host}/syncs` with the stack in the body |
| Events | History of reconcile events (time, host and stack, commit, duration, result), newest first across every host, with a host select and a result select and a Load older events button that pages back. At most 1000 events per host are kept. | `GET /v1/events` (`limit`, `cursor`, `host`, `result`) |
| Sync | Three scopes (all hosts, one host picked in a select, one stack picked in a host and a stack select) and the per-host result of the last run: synced with a summary, or the failure reason. | `POST /v1/syncs`, `POST /v1/hosts/{host}/syncs` |

Every screen has Default, Empty, Loading and Error frames at desktop and narrow widths.

The dashboard follows the fleet as the controller pushes it. The Overview subtitle says which state that is, with an 8px dot before the word: `target a1b2c3d · ● live` (`status/ok`) while the stream is open, and `target a1b2c3d · ● reconnecting, last update 40 s ago` (`status/warn`) while it is broken and the fleet stays on screen, with the Error banner and its Retry above the tiles. On narrow the dot and its words wrap to a second line together.

The Events screen reads its first page again when a newer event arrives. Once older pages are loaded it keeps the list still and shows a secondary `New events · show newest` button above it instead.

`Served at` sits under the Stack diff's tiles: a section label, then one bordered row per route with its address (mono link, `accent/text`) and the service it reaches (`text/muted`), side by side on desktop and stacked on narrow. It is absent when the stack serves nothing or is not running. Links open in a new tab.

> **Diff route.** `GET /v1/hosts/{host}/stacks/{stack}/diff` (#332) answers the desired and running compose texts and the override Aegis renders for each node. Its `404` (`no_such_host`, `no_such_stack`) and `409` (`not_ready`) are this screen's errors.

## Colors

Semantic roles. Every pair of text on its background, in both themes, meets WCAG 2.2 AA (4.5:1 for text, 3:1 for the strong border and focus ring), checked against the values below.

| Token | Dark | Light | Role |
|-------|------|-------|------|
| `bg/canvas` | `#0f1115` | `#f4f5f8` | Page background |
| `bg/surface` | `#161a21` | `#ffffff` | Rows, tiles, panes, header |
| `bg/raised` | `#1e232c` | `#eceef3` | Secondary buttons, pane headers |
| `border/default` | `#313947` | `#c9cfdb` | Row and tile outlines |
| `border/strong` | `#707b8d` | `#6b7587` | Interactive outlines (3:1 on surface and raised) |
| `text/primary` | `#e8ebf1` | `#12161d` | Body and headings |
| `text/muted` | `#a6afbd` | `#4a5363` | Secondary text, metadata |
| `accent/solid` | `#4f5bd5` | `#3b46bf` | Primary button fill |
| `accent/on-solid` | `#ffffff` | `#ffffff` | Text on the primary button |
| `accent/text` | `#a5b0ff` | `#2f3aa8` | Links, ghost buttons, active navigation |
| `accent/tint` | `#222749` | `#e4e7fb` | Accent-tinted areas |
| `focus/ring` | `#a5b0ff` | `#2f3aa8` | Keyboard focus ring |
| `status/ok`, `-tint` | `#4ade80`, `#12281b` | `#146c35`, `#dcf3e4` | Converged, running, synced |
| `status/warn`, `-tint` | `#fbbf24`, `#2e2410` | `#8a4b06`, `#fbecd0` | Pending, behind, rejected, invalid, proposed |
| `status/danger`, `-tint` | `#ff8a8a`, `#331619` | `#b01c1c`, `#fbe1e1` | Failed, unreachable, errors |
| `status/neutral`, `-tint` | `#a6afbd`, `#242a34` | `#4a5363`, `#e6e9ef` | Unknown, unanswered, orphaned, purged |
| `diff/add-bg` | `#12281b` | `#dcf3e4` | Line in git, not running |
| `diff/remove-bg` | `#331619` | `#fbe1e1` | Line running, not in git |
| `diff/generated-bg` | `#222749` | `#e4e7fb` | Lines of the rendered override |

Status never relies on colour alone: every badge carries a dot and a word, and the diff panes carry a header naming the source.

## Typography

Inter for the interface and Roboto Mono for commits, paths and compose text.

| Token | Size | Weight | Use |
|-------|------|--------|-----|
| `type/headline` | 28 | 600 | Screen title (20 on narrow) |
| `type/title` | 20 | 600 | Empty-state heading |
| `type/subhead` | 16 | 600 | Sync scope cards, brand name |
| `type/body` | 14 | 400 and 500 | Prose, buttons |
| `type/label` | 13 | 500 | Row metadata, breadcrumbs |
| `type/caption` | 12 | 500 | Badges, tile labels, section labels (uppercase, 6% tracking) |
| mono | 13 | 400 | Commits, paths, diff lines |

The target commit of a stat tile is Roboto Mono 600 at the tile value's size: 28, and 20 on narrow.

## Layout

- **Spacing scale** (4px base): `space/1` 4, `space/2` 8, `space/3` 12, `space/4` 16, `space/5` 24, `space/6` 32, `space/7` 48.
- **Desktop (1440).** A 56px header (brand, navigation Overview, Events and Sync, target commit and the theme toggle at the right), then a content area with 32px padding and 24px between blocks. Stat tiles share the row equally; rows and panes fill the width. Rows and tables are aligned columns, so the same field sits in the same place in every row; a flexible detail column takes the leftover width and holds the useful text (a reason, a violation), never a gap.
- **Narrow (390).** The header shrinks to brand, target commit, the theme toggle and a menu, 60px high. The content has 16px padding. Stat tiles wrap two per row, rows become cards (path and badge on the first line, metadata below; rows stay cards up to 1024px, where their columns fit), the sync scope cards and the diff panes stack vertically, and the sync action goes under the title.
- **Hierarchy.** Title, then stat tiles, then lists in order of urgency: hosts, needs attention, secondary panels.

## Elevation & Depth

Flat. Depth comes from the three surface levels (`bg/canvas`, `bg/surface`, `bg/raised`) and 1px borders, never shadows. The dashed empty-state card marks a placeholder. The Loading state uses skeleton rows (static bars, no shimmer, so reduced motion needs no special case).

## Shapes

`radius/sm` 4px for buttons and skeleton bars, `radius/md` 8px for rows, tiles, panes and banners, `radius/full` for status badges.

## Components

All components live on the Components page of the Figma file. Variants are in Figma; this table names them and what they hold.

| Component | Variants and content |
|-----------|----------------------|
| Status badge | `Kind` = ok, warn, danger, neutral: a dot and a one-word label, tinted background |
| Button | `Variant` = primary, secondary, ghost; 36px high, 14px medium label |
| Host row | Aligned columns: hostname, status badge, reported commit (mono), stack count, run time, a flexible detail column (why it is behind, or unreachable), ghost `Sync` |
| Stack row | Aligned columns: stack directory (mono), status badge, a flexible detail column (violation or failure text), ghost action (`View diff`, `Review`). `Open` (off by default) adds the Open control before the action, for a running stack that serves a page. On narrow the card's second line holds the detail and, at its right, the Open control |
| Open control | `State` = Link, Collapsed, Expanded: a 36px ghost `Open` in `accent/text`. Link is one route, a plain link. Several routes are a disclosure button with a chevron that shows the Links panel. A stack with no served route has no control |
| Links panel | The routes of a stack with several, 4px below the Open control and aligned to its right edge: `bg/raised`, a 1px `border/strong` outline, `radius/md`, `space/2` padding, one 36px link per route (mono 13, `accent/text`, the address without its scheme). No shadow |
| Event entry | Full-width columns: age, host, stack (mono), result badge, commit, duration |
| Diff view | Desired and running panes side by side (stacked on narrow) and the rendered override pane below; lines carry the diff colours |
| App header | Brand, navigation with the active item in `accent/text`, the full target commit with its copy button, theme toggle. The commit takes the leftover width and ends in an ellipsis |
| Copy button | `State` = Idle, Copied: a 24px ghost icon button (two sheets, or a check) in `accent/text` beside the target commit in the header and the "Target commit" tiles. The commit is the full id, cut with an ellipsis; the button copies all of it and says "Copied" |
| Select | A native select for a sync scope (a host, or a stack of a host): 36px, `bg/raised` with a `border/strong` outline, the value in `text/primary` and a chevron in `text/muted`. Its accessible name says what it picks |
| Theme toggle | `State` = Auto, Dark, Light: a 36px ghost icon button (monitor, moon, sun) in `accent/text`. A click moves Auto -> Dark -> Light -> Auto; Auto follows the system (`prefers-color-scheme`), and its accessible name says the state in words |
| Sync result row | Columns: host, `Synced` or `Failed` badge (`Syncing` while it runs), stack count, duration, and the summary or failure reason |
| Error banner | Title, explanation, optional action; the action is hidden for `403` and `421` |
| Skeleton row | Static grey bars on a row, for the Loading state |

Event results map to badges: `running` ok; `failed` danger; `invalid` warn; `orphaned`, `purged` and `unanswered` neutral.

## Do's and Don'ts

- Do keep colour for state. Do not tint decoration, headings or icons with the status colours.
- Do pair every colour with a word or shape.
- Do show the commit as monospace text and the diff as three labelled panes (desired, running, rendered override).
- Do give every screen the four states: default, empty, loading and error. An empty state says what to do next.
- Do keep errors specific to their cause (`403`, `421`, `404`, `502`, unreachable) and say what is unaffected.
- Don't add a login or a role screen: the tailnet is the perimeter and there is one operator.
- Don't use shadows, gradients or animation to carry meaning.
- Don't hand-edit this file for a design change: change Figma and regenerate.
