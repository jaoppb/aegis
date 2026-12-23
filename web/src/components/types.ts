// The props of the dashboard's components (named after their Figma components, DESIGN.md
// Components), kept apart so each component module exports only its component.

/** The state a badge shows: green, amber, red or grey, always with a word. */
type StatusKind = "danger" | "neutral" | "ok" | "warn";

interface StatusBadgeProps {
  readonly kind: StatusKind;
  readonly label: string;
}

/** The look of a button: the accent fill, a raised surface, or accent text alone. */
type ButtonVariant = "ghost" | "primary" | "secondary";

/** An action a component offers, such as Retry, Sync or View diff. */
interface Action {
  readonly label: string;
  readonly onClick: () => void;
}

interface HostRowProps {
  readonly host: string;
  readonly href?: string;
  readonly status: StatusBadgeProps;
  readonly commit: string;
  readonly stacks: string;
  readonly took: string;
  readonly detail: string;
  readonly onSync?: () => void;
  readonly syncing?: boolean;
}

/** A web page a stack serves: its address without the scheme, the service behind it and the URL. */
interface ServedLink {
  readonly address: string;
  readonly service: string;
  readonly url: string;
}

interface StackRowProps {
  readonly directory: string;
  readonly href?: string;
  readonly status: StatusBadgeProps;
  readonly detail: string;
  readonly action?: Action;
  /** The pages the stack serves, when it is running: the row has an Open control for them. */
  readonly links?: readonly ServedLink[];
}

interface EventEntryProps {
  readonly age: string;
  readonly host: string;
  readonly stack: string;
  readonly result: StatusBadgeProps;
  readonly commit: string;
  readonly duration: string;
}

interface SyncResultRowProps {
  readonly host: string;
  readonly result: StatusBadgeProps;
  readonly stacks: string;
  readonly duration: string;
  readonly summary: string;
}

interface ErrorBannerProps {
  readonly title: string;
  readonly explanation: string;
  readonly action?: Action;
}

/** Where a line of a pane stands: in both, only in git, only running, or rendered by Aegis. */
type DiffLineKind = "added" | "generated" | "removed" | "same";

/** A numbered line of a pane. */
interface DiffLine {
  readonly number: number;
  readonly text: string;
  readonly kind: DiffLineKind;
}

/** One labelled pane: its source in the header, then its lines. */
interface DiffPane {
  readonly heading: string;
  readonly lines: readonly DiffLine[];
}

interface DiffViewProps {
  readonly desired: DiffPane;
  readonly running: DiffPane;
  readonly override: DiffPane;
}

/** The screens the navigation leads to. */
type Section = "events" | "overview" | "sync";

export type {
  Action,
  ButtonVariant,
  DiffLine,
  DiffLineKind,
  DiffPane,
  DiffViewProps,
  ErrorBannerProps,
  EventEntryProps,
  HostRowProps,
  Section,
  ServedLink,
  StackRowProps,
  StatusBadgeProps,
  StatusKind,
  SyncResultRowProps,
};
