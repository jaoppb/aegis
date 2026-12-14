//! The event history of the controller: what each reconcile answer becomes in the history, and
//! how the history reads back into `GET /v1/fleet`.

use std::time::{SystemTime, UNIX_EPOCH};

use aegis_api::version_1::{EventResult, EventStatus, StackState, StatusReport};
use aegis_application::{
    Answer, Chronicle, Count, Ending, Entries, Entry, Happening, HistoryError, Timing, Took,
};
use aegis_domain::{HostName, Moment, RepoPath};

use crate::sqlite_history::SqliteChronicle;

/// How many events each host shows when the caller does not say.
pub(super) const DEFAULT_SHOWN: usize = 5;

/// The most events each host shows.
pub(super) const MOST_SHOWN: usize = 100;

/// The time now, in whole seconds since the Unix epoch.
pub(super) fn now() -> Moment {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    Moment::from_seconds(since.map_or(0, |elapsed| elapsed.as_secs()))
}

/// What the answer of the agent of `host` to a reconcile call adds to the history, at `moment`.
pub(super) fn entries_of(
    host: &HostName,
    answer: &Answer<StatusReport>,
    moment: Moment,
) -> Entries {
    let timing = Timing::when(moment);
    let Ok(confirmed) = answer else {
        let unanswered = Entry::new(host.clone(), Happening::unanswered(), timing);
        return Entries::new(vec![unanswered]);
    };
    let report = confirmed.report();
    let timing = timing.lasting(report.took_ms().map(Took::from_milliseconds));
    let stacks = report.stacks().iter();
    let entries = stacks.filter_map(|stack| {
        let directory = RepoPath::new(stack.directory()).ok()?;
        let happening = Happening::of_stack(
            confirmed.commit().clone(),
            directory,
            ending_of(stack.state()),
        );
        Some(Entry::new(host.clone(), happening, timing))
    });
    Entries::new(entries.collect())
}

const fn ending_of(state: StackState) -> Ending {
    match state {
        StackState::Running => Ending::Running,
        StackState::Failed => Ending::Failed,
        StackState::Invalid => Ending::Invalid,
        StackState::Orphaned => Ending::Orphaned,
        StackState::Purged => Ending::Purged,
    }
}

const fn result_of(ending: Ending) -> EventResult {
    match ending {
        Ending::Running => EventResult::Running,
        Ending::Failed => EventResult::Failed,
        Ending::Invalid => EventResult::Invalid,
        Ending::Orphaned => EventResult::Orphaned,
        Ending::Purged => EventResult::Purged,
        Ending::Unanswered => EventResult::Unanswered,
    }
}

fn event_status(entry: &Entry, moment: Moment) -> EventStatus {
    let happening = entry.happening();
    let ago = moment.since(entry.timing().moment()).as_secs();
    let status = EventStatus::new(entry.host().as_str(), result_of(happening.ending()), ago);
    let status = status.lasting(entry.timing().took().map(Took::milliseconds));
    match (happening.commit(), happening.stack()) {
        (Some(commit), Some(stack)) => status.of_stack(commit.as_str(), stack.as_str()),
        _ => status,
    }
}

/// Keep `entries` in the history.
pub(super) async fn keep(chronicle: &SqliteChronicle, entries: &Entries) {
    if !entries.is_empty() && chronicle.append(entries).await.is_err() {
        tracing::warn!("the event history could not be written");
    }
}

/// The newest `shown` events of `host`, or of every host, as the wire shows them. A history that
/// cannot be read shows none, and is logged without a cause.
pub(super) async fn shown(
    chronicle: &SqliteChronicle,
    host: Option<&HostName>,
    shown: usize,
) -> Vec<EventStatus> {
    let limit = Count::new(shown.min(MOST_SHOWN));
    let moment = now();
    let read = chronicle.recent(host, limit).await;
    read.map_or_else(unreadable, |entries| {
        let each = entries.iter();
        each.map(|entry| event_status(entry, moment)).collect()
    })
}

fn unreadable(_cause: HistoryError) -> Vec<EventStatus> {
    tracing::warn!("the event history could not be read");
    Vec::new()
}
