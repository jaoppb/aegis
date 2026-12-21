//! The event history in `SQLite`: a file in the controller's state directory, or memory when it
//! has none.
//!
//! One connection serves everything behind a mutex, so the writes queue and an in-memory database
//! is one database. The calls run on the blocking pool of `tokio`. Each host keeps its newest
//! [`KEPT_PER_HOST`] entries; older ones go on insert.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use aegis_application::{
    Chronicle, Count, Ending, Entries, Entry, Happening, HistoryError, Leaf, Page, Place, Timing,
    Took,
};
use aegis_domain::{CommitSha, HostName, Moment, RepoPath};
use rusqlite::{Connection, Row, params};

/// How many entries each host keeps.
const KEPT_PER_HOST: i64 = 1000;

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS events (\
    id INTEGER PRIMARY KEY AUTOINCREMENT, host TEXT NOT NULL, commit_sha TEXT, stack TEXT, \
    ending TEXT NOT NULL, at_seconds INTEGER NOT NULL, took_milliseconds INTEGER); \
    CREATE INDEX IF NOT EXISTS events_by_host ON events (host, id)";

const INSERT: &str = "INSERT INTO events (host, commit_sha, stack, ending, at_seconds, \
    took_milliseconds) VALUES (?1, ?2, ?3, ?4, ?5, ?6)";

const PRUNE: &str = "DELETE FROM events WHERE host = ?1 AND id NOT IN \
    (SELECT id FROM events WHERE host = ?1 ORDER BY id DESC LIMIT ?2)";

const RECENT: &str = "SELECT host, commit_sha, stack, ending, at_seconds, took_milliseconds \
    FROM (SELECT *, ROW_NUMBER() OVER (PARTITION BY host ORDER BY id DESC) AS place \
    FROM events WHERE (?1 IS NULL OR host = ?1)) WHERE place <= ?2 ORDER BY host, place";

const PAGE: &str = "SELECT host, commit_sha, stack, ending, at_seconds, took_milliseconds, id \
    FROM events WHERE (?1 IS NULL OR host = ?1) AND (?2 IS NULL OR ending = ?2) \
    AND (?3 IS NULL OR id < ?3) ORDER BY id DESC LIMIT ?4";

/// The history, kept by `SQLite`.
#[derive(Debug, Clone)]
pub struct SqliteChronicle {
    connection: Arc<Mutex<Connection>>,
}

impl SqliteChronicle {
    /// A history that lives in memory and is gone when the process ends.
    ///
    /// # Errors
    ///
    /// Returns [`HistoryError`] when the database cannot be opened.
    pub async fn in_memory() -> Result<Self, HistoryError> {
        blocking(|| Connection::open_in_memory().and_then(prepared)).await
    }

    /// A history kept in `file`, which is created when missing.
    ///
    /// # Errors
    ///
    /// Returns [`HistoryError`] when the file cannot be opened or its tables made.
    pub async fn in_file(file: &Path) -> Result<Self, HistoryError> {
        let file = file.to_owned();
        blocking(move || Connection::open(file).and_then(prepared)).await
    }

    async fn run<Done, Work>(&self, work: Work) -> Result<Done, HistoryError>
    where
        Done: Send + 'static,
        Work: FnOnce(&Connection) -> Result<Done, rusqlite::Error> + Send + 'static,
    {
        let connection = Arc::clone(&self.connection);
        let joined = tokio::task::spawn_blocking(move || work(&locked(&connection))).await;
        joined
            .map_err(|_| HistoryError::Unavailable)?
            .map_err(unavailable)
    }
}

fn locked(connection: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    connection.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn blocking<Open>(open: Open) -> Result<SqliteChronicle, HistoryError>
where
    Open: FnOnce() -> Result<Connection, rusqlite::Error> + Send + 'static,
{
    let opened = tokio::task::spawn_blocking(open).await;
    let connection = opened
        .map_err(|_| HistoryError::Unavailable)?
        .map_err(unavailable)?;
    Ok(SqliteChronicle {
        connection: Arc::new(Mutex::new(connection)),
    })
}

fn prepared(connection: Connection) -> Result<Connection, rusqlite::Error> {
    connection.execute_batch(SCHEMA)?;
    Ok(connection)
}

fn unavailable(_cause: rusqlite::Error) -> HistoryError {
    HistoryError::Unavailable
}

/// A `u64` as `SQLite` keeps integers, saturating.
fn signed(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn insert(connection: &Connection, entry: &Entry) -> Result<(), rusqlite::Error> {
    let happening = entry.happening();
    let timing = entry.timing();
    let took = timing.took().map(Took::milliseconds).map(signed);
    connection.execute(
        INSERT,
        params![
            entry.host().as_str(),
            happening.commit().map(CommitSha::as_str),
            happening.stack().map(RepoPath::as_str),
            happening.ending().word(),
            signed(timing.moment().seconds()),
            took,
        ],
    )?;
    connection.execute(PRUNE, params![entry.host().as_str(), KEPT_PER_HOST])?;
    Ok(())
}

fn insert_all(connection: &Connection, entries: &Entries) -> Result<(), rusqlite::Error> {
    entries
        .iter()
        .try_for_each(|entry| insert(connection, entry))
}

fn select(
    connection: &Connection,
    host: Option<&str>,
    limit: i64,
) -> Result<Entries, rusqlite::Error> {
    let mut statement = connection.prepare(RECENT)?;
    let rows = statement.query_map(params![host, limit], |row| Ok(entry_of(row)))?;
    let read = rows.collect::<Result<Vec<_>, _>>()?;
    Ok(Entries::new(read.into_iter().flatten().collect()))
}

/// What a page reads: the sieve as `SQLite` takes it, the id the page goes before, and how many
/// rows to read (one more than the page holds, to know whether another page follows).
struct Reading {
    host: Option<String>,
    ending: Option<&'static str>,
    before: Option<i64>,
    rows: i64,
}

impl Reading {
    fn from_leaf(leaf: &Leaf) -> Self {
        let sieve = leaf.sieve();
        Self {
            host: sieve.host().map(|name| name.as_str().to_owned()),
            ending: sieve.ending().map(Ending::word),
            before: leaf.start().map(|place| signed(place.number())),
            rows: i64::try_from(leaf.limit().get().saturating_add(1)).unwrap_or(i64::MAX),
        }
    }
}

/// A row of the history and the number it is kept under.
struct Numbered {
    number: u64,
    entry: Option<Entry>,
}

fn numbered(row: &Row<'_>) -> Result<Numbered, rusqlite::Error> {
    let number = u64::try_from(row.get::<_, i64>(6)?).unwrap_or(0);
    Ok(Numbered {
        number,
        entry: entry_of(row),
    })
}

fn leaf_of(
    connection: &Connection,
    reading: &Reading,
    limit: usize,
) -> Result<Page, rusqlite::Error> {
    let mut statement = connection.prepare(PAGE)?;
    let parameters = params![reading.host, reading.ending, reading.before, reading.rows];
    let rows = statement.query_map(parameters, numbered)?;
    let mut read = rows.collect::<Result<Vec<_>, _>>()?;
    let more = read.len() > limit;
    read.truncate(limit);
    let next = read
        .last()
        .filter(|_| more)
        .map(|last| Place::new(last.number));
    let entries = read.into_iter().filter_map(|row| row.entry).collect();
    Ok(Page::new(Entries::new(entries), next))
}

impl Chronicle for SqliteChronicle {
    async fn append(&self, entries: &Entries) -> Result<(), HistoryError> {
        let entries = entries.clone();
        self.run(move |connection| insert_all(connection, &entries))
            .await
    }

    async fn recent(&self, host: Option<&HostName>, limit: Count) -> Result<Entries, HistoryError> {
        let host = host.map(|name| name.as_str().to_owned());
        let limit = i64::try_from(limit.get()).unwrap_or(i64::MAX);
        self.run(move |connection| select(connection, host.as_deref(), limit))
            .await
    }

    async fn page(&self, leaf: &Leaf) -> Result<Page, HistoryError> {
        let reading = Reading::from_leaf(leaf);
        let limit = leaf.limit().get();
        self.run(move |connection| leaf_of(connection, &reading, limit))
            .await
    }
}

/// The entry a row holds, or nothing for a row that does not read back (an old or edited file).
fn entry_of(row: &Row<'_>) -> Option<Entry> {
    let host = HostName::new(row.get::<_, String>(0).ok()?).ok()?;
    let ending = Ending::from_word(&row.get::<_, String>(3).ok()?)?;
    let commit = row.get::<_, Option<String>>(1).ok()?;
    let stack = row.get::<_, Option<String>>(2).ok()?;
    let seconds = u64::try_from(row.get::<_, i64>(4).ok()?).ok()?;
    let took = row.get::<_, Option<i64>>(5).ok()?;
    let took = took.and_then(|value| u64::try_from(value).ok());
    let happening = happening_of(commit, stack, ending)?;
    let moment = Moment::from_seconds(seconds);
    let timing = Timing::when(moment).lasting(took.map(Took::from_milliseconds));
    Some(Entry::new(host, happening, timing))
}

fn happening_of(
    commit: Option<String>,
    stack: Option<String>,
    ending: Ending,
) -> Option<Happening> {
    match (commit, stack) {
        (Some(commit), Some(stack)) => Some(Happening::of_stack(
            CommitSha::new(commit).ok()?,
            RepoPath::new(stack).ok()?,
            ending,
        )),
        _ => Some(Happening::unanswered()),
    }
}
