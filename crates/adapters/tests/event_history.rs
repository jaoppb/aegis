//! The event history in `SQLite`: what is kept reads back, per host, newest first, and each host
//! keeps a bounded number.

use aegis_adapters::SqliteChronicle;
use aegis_application::{
    Chronicle, Count, Ending, Entries, Entry, Happening, Leaf, Sieve, Timing, Took,
};
use aegis_domain::{CommitSha, HostName, Moment, RepoPath};

#[cfg(test)]
fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
fn host(name: &str) -> HostName {
    HostName::new(name).unwrap()
}

#[cfg(test)]
fn entry(name: &str, seconds: u64) -> Entry {
    let stack = RepoPath::new(format!("hosts/{name}/web")).unwrap();
    let commit = CommitSha::new("abc1234").unwrap();
    let happening = Happening::of_stack(commit, stack, Ending::Running);
    let timing = Timing::when(Moment::from_seconds(seconds));
    let took = Some(Took::from_milliseconds(40));
    Entry::new(host(name), happening, timing.lasting(took))
}

#[cfg(test)]
fn seen(entries: &Entries) -> Vec<(String, u64)> {
    let each = entries.iter();
    let pairs = each.map(|found| {
        (
            found.host().as_str().to_owned(),
            found.timing().moment().seconds(),
        )
    });
    pairs.collect()
}

#[test]
fn an_entry_reads_back_with_its_commit_stack_and_duration() {
    block_on(async {
        let chronicle = SqliteChronicle::in_memory().await.unwrap();
        let kept = entry("box", 10);
        let entries = Entries::new(vec![kept.clone()]);
        chronicle.append(&entries).await.unwrap();
        let read = chronicle.recent(None, Count::new(5)).await.unwrap();
        assert_eq!(read, Entries::new(vec![kept]));
    });
}

#[test]
fn the_newest_entries_of_each_host_come_first_and_stop_at_the_limit() {
    block_on(async {
        let chronicle = SqliteChronicle::in_memory().await.unwrap();
        let all = [("box", 1), ("box", 2), ("box", 3), ("other", 4)];
        let entries = all.map(|(name, seconds)| entry(name, seconds));
        chronicle
            .append(&Entries::new(entries.to_vec()))
            .await
            .unwrap();
        let read = chronicle.recent(None, Count::new(2)).await.unwrap();
        let wanted = [("box", 3), ("box", 2), ("other", 4)];
        assert_eq!(
            seen(&read),
            wanted.map(|(name, second)| (name.to_owned(), second))
        );
    });
}

#[test]
fn one_host_can_be_asked_for_alone() {
    block_on(async {
        let chronicle = SqliteChronicle::in_memory().await.unwrap();
        let both = vec![entry("box", 1), entry("other", 2)];
        chronicle.append(&Entries::new(both)).await.unwrap();
        let read = chronicle
            .recent(Some(&host("other")), Count::new(5))
            .await
            .unwrap();
        assert_eq!(seen(&read), vec![("other".to_owned(), 2)]);
    });
}

#[test]
fn a_host_keeps_only_its_newest_thousand_entries() {
    block_on(async {
        let chronicle = SqliteChronicle::in_memory().await.unwrap();
        let many: Vec<_> = (0..1005).map(|seconds| entry("box", seconds)).collect();
        chronicle.append(&Entries::new(many)).await.unwrap();
        let read = chronicle.recent(None, Count::new(5000)).await.unwrap();
        let times: Vec<u64> = seen(&read).into_iter().map(|(_, second)| second).collect();
        assert_eq!((times.len(), times.iter().min()), (1000, Some(&5)));
    });
}

#[test]
fn a_failed_call_is_kept_without_a_commit_or_stack() {
    block_on(async {
        let chronicle = SqliteChronicle::in_memory().await.unwrap();
        let timing = Timing::when(Moment::from_seconds(9));
        let silent = Entry::new(host("box"), Happening::unanswered(), timing);
        let entries = Entries::new(vec![silent.clone()]);
        chronicle.append(&entries).await.unwrap();
        let read = chronicle.recent(None, Count::new(5)).await.unwrap();
        assert_eq!(read, Entries::new(vec![silent]));
    });
}

#[test]
fn a_file_keeps_the_history_across_a_reopen() {
    block_on(async {
        let directory = std::env::temp_dir().join(format!("aegis-history-{}", std::process::id()));
        tokio::fs::create_dir_all(&directory).await.unwrap();
        let file = directory.join("events.db");
        let first = SqliteChronicle::in_file(&file).await.unwrap();
        first
            .append(&Entries::new(vec![entry("box", 1)]))
            .await
            .unwrap();
        drop(first);
        let second = SqliteChronicle::in_file(&file).await.unwrap();
        let read = second.recent(None, Count::new(5)).await.unwrap();
        tokio::fs::remove_dir_all(&directory).await.unwrap();
        assert_eq!(seen(&read), vec![("box".to_owned(), 1)]);
    });
}

#[cfg(test)]
async fn six_entries() -> SqliteChronicle {
    let chronicle = SqliteChronicle::in_memory().await.unwrap();
    let all = [
        ("box", 1),
        ("other", 2),
        ("box", 3),
        ("other", 4),
        ("box", 5),
        ("box", 6),
    ];
    let entries = all.map(|(name, seconds)| entry(name, seconds));
    chronicle
        .append(&Entries::new(entries.to_vec()))
        .await
        .unwrap();
    chronicle
}

#[cfg(test)]
fn seconds_of(page: &aegis_application::Page) -> Vec<u64> {
    let each = page.entries().iter();
    each.map(|found| found.timing().moment().seconds())
        .collect()
}

#[test]
fn pages_continue_from_the_place_of_the_page_before_until_the_end() {
    block_on(async {
        let chronicle = six_entries().await;
        let mut leaf = Leaf::first(Sieve::new(), Count::new(4));
        let first = chronicle.page(&leaf).await.unwrap();
        assert_eq!(seconds_of(&first), [6, 5, 4, 3]);
        leaf = leaf.before(first.next().unwrap());
        let last = chronicle.page(&leaf).await.unwrap();
        assert_eq!(seconds_of(&last), [2, 1]);
        assert_eq!(last.next(), None);
    });
}

#[test]
fn a_page_with_exactly_the_limit_left_has_no_next_place() {
    block_on(async {
        let chronicle = six_entries().await;
        let page = chronicle
            .page(&Leaf::first(Sieve::new(), Count::new(6)))
            .await
            .unwrap();
        assert_eq!(page.entries().iter().count(), 6);
        assert_eq!(page.next(), None);
    });
}

#[test]
fn a_page_keeps_only_the_host_and_ending_of_its_sieve() {
    block_on(async {
        let chronicle = six_entries().await;
        let sieve = Sieve::new().of_host(host("other")).ended(Ending::Running);
        let page = chronicle
            .page(&Leaf::first(sieve, Count::new(5)))
            .await
            .unwrap();
        assert_eq!(
            seen(page.entries()),
            [("other".to_owned(), 4), ("other".to_owned(), 2)]
        );
        let failed = Sieve::new().ended(Ending::Failed);
        let none = chronicle
            .page(&Leaf::first(failed, Count::new(5)))
            .await
            .unwrap();
        assert!(none.entries().is_empty());
    });
}
