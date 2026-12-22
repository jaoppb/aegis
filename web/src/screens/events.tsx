import type { VNode } from "preact";
import { useCallback, useEffect, useState } from "preact/hooks";
import { type EventPage, type EventResult, type Failure, getEvents, type Outcome, type Schemas } from "../api.ts";
import { Button } from "../components/button.tsx";
import { ErrorBanner } from "../components/error-banner.tsx";
import { EventEntry } from "../components/event-entry.tsx";
import { Select } from "../components/select.tsx";
import { SkeletonRow } from "../components/skeleton-row.tsx";
import { bannerOf } from "../errors.ts";
import { eventLine } from "../fleet.ts";
import { isSyncing, useFleet, useSyncing } from "../state.ts";
import { EmptyCard, Page, Rows } from "./parts.tsx";
import { mappedHosts } from "./sync-actions.ts";

/** How many events a page holds. */
const pageSize = 50;

/** The first status of a server error: the controller could not read its history. */
const serverError = 500;

const results: readonly EventResult[] = ["running", "failed", "invalid", "orphaned", "purged", "unanswered"];

const hostPrefix = "Host: ";
const resultPrefix = "Result: ";
const allHosts = `${hostPrefix}all`;
const allResults = `${resultPrefix}all`;

/** The filters of the screen, kept in the URL query (?host=&result=). */
interface Filters {
  readonly host: string | undefined;
  readonly result: EventResult | undefined;
}

const isResult = (value: string | null): value is EventResult => results.some((result) => result === value);

const resultOf = (value: string | null): EventResult | undefined => {
  if (isResult(value)) {
    return value;
  }
  return undefined;
};

const filtersOfUrl = (): Filters => {
  const search = new URLSearchParams(globalThis.location.search);
  return { host: search.get("host") ?? undefined, result: resultOf(search.get("result")) };
};

/** The address of the screen with `filters` in its query. */
const addressOf = (filters: Filters): string => {
  const search = new URLSearchParams();
  for (const [key, value] of Object.entries(filters)) {
    if (typeof value === "string") {
      search.set(key, value);
    }
  }
  const query = search.toString();
  if (query === "") {
    return globalThis.location.pathname;
  }
  return `?${query}`;
};

/** The pages read so far, and the cursor of the next one. */
type History =
  | { readonly status: "loading" }
  | { readonly status: "failed"; readonly failure: Failure }
  | {
      readonly status: "ready";
      readonly events: readonly Schemas["EventStatus"][];
      readonly cursor: string | undefined;
      readonly isLoadingMore: boolean;
    };

/** The history after reading one more page onto `events`. */
const afterPage = (events: readonly Schemas["EventStatus"][], outcome: Outcome<EventPage>): History => {
  if (!outcome.ok) {
    return { failure: outcome.failure, status: "failed" };
  }
  const cursor = outcome.answer.next_cursor ?? undefined;
  return { cursor, events: [...events, ...outcome.answer.events], isLoadingMore: false, status: "ready" };
};

const pageOf = async (filters: Filters, cursor: string | undefined): Promise<Outcome<EventPage>> =>
  await getEvents({ cursor, host: filters.host, limit: pageSize, result: filters.result });

/** Read the first page when mounted, and older ones on demand; the parent remounts it for new filters. */
const useHistory = (filters: Filters): { readonly history: History; readonly older: () => void } => {
  const [history, setHistory] = useState<History>({ status: "loading" });
  useEffect(() => {
    const load = async (): Promise<void> => setHistory(afterPage([], await pageOf(filters, undefined)));
    void load();
  }, [filters]);
  const older = useCallback((): void => {
    if (history.status !== "ready" || history.cursor === undefined || history.isLoadingMore) {
      return;
    }
    const before = history;
    setHistory({ ...before, isLoadingMore: true });
    const load = async (): Promise<void> => setHistory(afterPage(before.events, await pageOf(filters, before.cursor)));
    void load();
  }, [history, filters]);
  return { history, older };
};

/** A select's value for an optional filter: the prefixed value, or the prefix's "all". */
const shown = (prefix: string, value: string | undefined): string => `${prefix}${value ?? "all"}`;

/** The value a select's option names: what follows the prefix, nothing for "all". */
const picked = (option: string, prefix: string): string | undefined => {
  const value = option.slice(prefix.length);
  if (value === "all") {
    return undefined;
  }
  return value;
};

interface FilterProps {
  readonly filters: Filters;
  readonly onChange: (filters: Filters) => void;
}

const FilterSelects = ({ filters, onChange }: FilterProps): VNode => {
  const { fleet } = useFleet();
  const hosts = mappedHosts(fleet ?? { hosts: [] });
  const pickHost = useCallback(
    (option: string): void => onChange({ ...filters, host: picked(option, hostPrefix) }),
    [filters, onChange],
  );
  const pickResult = useCallback(
    (option: string): void => onChange({ ...filters, result: resultOf(picked(option, resultPrefix) ?? null) }),
    [filters, onChange],
  );
  return (
    <div className="flex flex-wrap gap-2">
      <Select
        label="Host"
        onChange={pickHost}
        options={[allHosts, ...hosts.map((host) => `${hostPrefix}${host}`)]}
        value={shown(hostPrefix, filters.host)}
      />
      <Select
        label="Result"
        onChange={pickResult}
        options={[allResults, ...results.map((result) => `${resultPrefix}${result}`)]}
        value={shown(resultPrefix, filters.result)}
      />
    </div>
  );
};

const NoEvents = ({ filters }: { readonly filters: Filters }): VNode => {
  const syncing = useSyncing();
  const { fleet } = useFleet();
  const { start } = syncing;
  const syncAll = useCallback(
    (): void => void start({ kind: "fleet" }, mappedHosts(fleet ?? { hosts: [] })),
    [start, fleet],
  );
  if (filters.host !== undefined || filters.result !== undefined) {
    return (
      <EmptyCard title="No matching events">
        <p>No event in the history has this host and result. Choose other filters, or all.</p>
      </EmptyCard>
    );
  }
  return (
    <EmptyCard title="No events yet">
      <p>Events appear after the first reconcile. Trigger a sync to see one now.</p>
      <Button busy={isSyncing(syncing) || fleet === undefined} onClick={syncAll} variant="primary">
        Sync all
      </Button>
    </EmptyCard>
  );
};

const HistoryFailure = ({ failure, retry }: { readonly failure: Failure; readonly retry: () => void }): VNode => {
  const action = { label: "Retry", onClick: retry };
  if (failure.kind === "problem" && failure.status >= serverError) {
    return (
      <ErrorBanner
        action={action}
        explanation="The controller answered with an error while reading the event history. History only is affected; running stacks are not."
        title="Could not load events"
      />
    );
  }
  return <ErrorBanner {...bannerOf(failure, action)} />;
};

const eventKey = (event: Schemas["EventStatus"]): string =>
  [event.host, event.seconds_ago, event.stack, event.result, event.commit].join(":");

const Pages = ({
  events,
  cursor,
  isLoadingMore,
  older,
}: {
  readonly events: readonly Schemas["EventStatus"][];
  readonly cursor: string | undefined;
  readonly isLoadingMore: boolean;
  readonly older: () => void;
}): VNode => (
  <>
    <Rows>
      {events.map((event) => (
        <EventEntry key={eventKey(event)} {...eventLine(event)} />
      ))}
    </Rows>
    {cursor !== undefined && (
      <div className="self-start">
        <Button busy={isLoadingMore} onClick={older} variant="secondary">
          Load older events
        </Button>
      </div>
    )}
  </>
);

/** One reading of the history for `filters`; the screen remounts it for new filters or a retry. */
const HistoryReading = ({ filters, retry }: { readonly filters: Filters; readonly retry: () => void }): VNode => {
  const { history, older } = useHistory(filters);
  if (history.status === "loading") {
    return (
      <Rows>
        <SkeletonRow />
        <SkeletonRow />
        <SkeletonRow />
        <SkeletonRow />
      </Rows>
    );
  }
  if (history.status === "failed") {
    return <HistoryFailure failure={history.failure} retry={retry} />;
  }
  if (history.events.length === 0) {
    return <NoEvents filters={filters} />;
  }
  return <Pages cursor={history.cursor} events={history.events} isLoadingMore={history.isLoadingMore} older={older} />;
};

/** The Events screen (Figma 9:1697): the reconcile history, newest first, filtered and paged. */
const EventsScreen = (): VNode => {
  const [filters, setFilters] = useState<Filters>(filtersOfUrl);
  const [attempt, setAttempt] = useState(0);
  const change = useCallback((next: Filters): void => {
    globalThis.history.replaceState(null, "", addressOf(next));
    setFilters(next);
  }, []);
  const retry = useCallback((): void => setAttempt((last) => last + 1), []);
  const key = `${filters.host ?? ""}:${filters.result ?? ""}:${attempt}`;
  return (
    <Page action={<FilterSelects filters={filters} onChange={change} />} subtitle="latest 1000 per host" title="Events">
      <HistoryReading filters={filters} key={key} retry={retry} />
    </Page>
  );
};

export { EventsScreen };
