//! The logging settings, and the events the tracing adapter writes for each decision.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use aegis_adapters::logging::{Defaults, Format, LoggingError, Tracing, settings};
use aegis_application::{
    Approval, ApprovalEvent, Count, Event, Events, FailureKind, InstallEvent, Joined, LookEvent,
    PurgeKind, ReconcileEvent, RecordKind, RenderEvent, SkipKind, SweepSkip, SyncEvent,
    TailnetCause, TailnetEvent, UpdateEvent, Written,
};
use aegis_domain::{CommitSha, HostName, NodeLabel, RepoPath, StackName, TombstoneError};
use tracing::field::{Field, Visit};
use tracing::{Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt};

/// What one event looked like to a subscriber.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    level: Level,
    target: String,
    message: String,
    fields: Vec<String>,
}

#[cfg(test)]
#[derive(Default)]
struct Names {
    message: String,
    fields: Vec<String>,
}

#[cfg(test)]
impl Visit for Names {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let name = field.name();
        let is_message = name == "message";
        self.message
            .extend(is_message.then(|| format!("{value:?}")));
        self.fields.extend((!is_message).then(|| name.to_owned()));
    }
}

#[cfg(test)]
#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<Seen>>>);

#[cfg(test)]
impl<Sub: Subscriber> Layer<Sub> for Capture {
    fn on_event(&self, event: &tracing::Event<'_>, _context: Context<'_, Sub>) {
        let mut names = Names::default();
        event.record(&mut names);
        let meta = tracing::Event::metadata(event);
        self.0.lock().unwrap().push(Seen {
            level: *meta.level(),
            target: meta.target().to_owned(),
            message: names.message,
            fields: names.fields,
        });
    }
}

#[cfg(test)]
fn seen(event: &Event) -> Seen {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::registry().with(capture.clone());
    tracing::subscriber::with_default(subscriber, || Tracing.record(event));
    let found = capture.0.lock().unwrap().clone();
    assert_eq!(found.len(), 1, "{found:?}");
    found[0].clone()
}

#[cfg(test)]
fn directory() -> RepoPath {
    RepoPath::new("hosts/host/web").unwrap()
}

#[cfg(test)]
fn commit() -> CommitSha {
    CommitSha::new("abc1234").unwrap()
}

#[cfg(test)]
fn stack() -> StackName {
    StackName::new("web").unwrap()
}

#[cfg(test)]
fn reconcile(event: ReconcileEvent) -> Seen {
    seen(&Event::Reconcile(event))
}

#[test]
fn the_defaults_are_info_for_services_and_warn_for_the_command_line() {
    let service = settings(None, None, Defaults::Service).unwrap();
    let cli = settings(None, None, Defaults::Cli).unwrap();
    assert_eq!(
        (service.directives(), service.format()),
        ("info", Format::Human)
    );
    assert_eq!(cli.directives(), "warn");
}

#[test]
fn a_variable_overrides_the_default_and_json_is_chosen_by_name() {
    let chosen = settings(Some("debug,hyper=off"), Some("json"), Defaults::Cli).unwrap();
    assert_eq!(chosen.directives(), "debug,hyper=off");
    assert_eq!(chosen.format(), Format::Json);
}

#[test]
fn a_bad_filter_names_its_variable_and_value() {
    let error = settings(Some("aegis=loud"), None, Defaults::Service).unwrap_err();
    assert!(matches!(&error, LoggingError::Filter { value } if value == "aegis=loud"));
    assert!(error.to_string().contains("AEGIS_LOG"));
}

#[test]
fn a_bad_format_names_its_variable_and_value() {
    let error = settings(None, Some("yaml"), Defaults::Service).unwrap_err();
    assert!(matches!(&error, LoggingError::Format { value } if value == "yaml"));
    assert!(error.to_string().contains("AEGIS_LOG_FORMAT"));
}

#[test]
fn a_deployed_stack_is_info_with_its_directory() {
    let found = reconcile(ReconcileEvent::Deployed {
        directory: directory(),
    });
    assert_eq!(found.level, Level::INFO);
    assert_eq!(found.target, "aegis::events");
    assert!(found.fields.contains(&"directory".to_owned()));
}

#[test]
fn failures_and_refusals_are_warnings() {
    let failed = ReconcileEvent::DeployFailed {
        directory: directory(),
    };
    let rejected = ReconcileEvent::Rejected {
        directory: directory(),
        violations: Count::new(2),
    };
    let refused = ReconcileEvent::PurgeRefused {
        directory: directory(),
        reason: TombstoneError::Reserved,
    };
    let deferred = ReconcileEvent::PurgeDeferred {
        directory: directory(),
    };
    for event in [failed, rejected, refused, deferred] {
        assert_eq!(reconcile(event).level, Level::WARN);
    }
}

#[test]
fn the_rejected_count_and_the_refusal_kind_are_fields() {
    let rejected = reconcile(ReconcileEvent::Rejected {
        directory: directory(),
        violations: Count::new(2),
    });
    assert!(rejected.fields.contains(&"count".to_owned()));
    let refused = reconcile(ReconcileEvent::PurgeRefused {
        directory: directory(),
        reason: TombstoneError::Reserved,
    });
    assert!(refused.fields.contains(&"reason".to_owned()));
}

#[test]
fn removal_decisions_that_change_nothing_are_info() {
    let held = ReconcileEvent::NodeHeld {
        directory: directory(),
        node: NodeLabel::new("app").unwrap(),
    };
    let purged = ReconcileEvent::Purged {
        directory: directory(),
        outcome: PurgeKind::Purged,
    };
    let skipped = ReconcileEvent::SweepSkipped {
        cause: SweepSkip::Scoped,
    };
    let swept = ReconcileEvent::Swept {
        projects: Count::new(1),
    };
    for event in [held, purged, skipped, swept] {
        assert_eq!(reconcile(event).level, Level::INFO);
    }
}

#[test]
fn an_interrupted_stack_is_logged_whether_or_not_it_recovers() {
    let recovered = ReconcileEvent::Recovered {
        directory: directory(),
    };
    let failed = ReconcileEvent::RecoveryFailed {
        directory: directory(),
    };
    assert_eq!(reconcile(recovered).level, Level::INFO);
    assert_eq!(reconcile(failed).level, Level::WARN);
}

#[test]
fn a_look_is_info_when_it_loads_and_a_warning_when_it_cannot() {
    let loaded = LookEvent::Loaded {
        commit: commit(),
        rejected: Count::new(0),
    };
    let unloadable = LookEvent::Unloadable {
        commit: commit(),
        violations: Count::new(1),
    };
    assert_eq!(seen(&Event::Look(loaded)).level, Level::INFO);
    assert_eq!(seen(&Event::Look(unloadable)).level, Level::WARN);
    assert_eq!(
        seen(&Event::Look(LookEvent::Unreachable)).level,
        Level::WARN
    );
}

#[test]
fn a_sync_decision_names_its_host_and_is_loud_only_when_a_call_failed() {
    let host = || HostName::new("alpha").unwrap();
    let skipped = SyncEvent::Skipped {
        host: host(),
        kind: SkipKind::Running,
    };
    let recorded = SyncEvent::Recorded { host: host() };
    let failed = SyncEvent::Failed {
        host: host(),
        kind: FailureKind::Timeout,
    };
    assert_eq!(seen(&Event::Sync(skipped)).level, Level::DEBUG);
    assert_eq!(seen(&Event::Sync(recorded)).level, Level::INFO);
    let found = seen(&Event::Sync(failed));
    assert_eq!(found.level, Level::WARN);
    assert!(found.fields.contains(&"host".to_owned()));
    assert!(found.fields.contains(&"kind".to_owned()));
}

#[test]
fn render_decisions_are_info_with_the_stack_or_the_record_state() {
    let rendered = RenderEvent::Rendered {
        stack: stack(),
        files: Written::Changed,
    };
    let kept = RenderEvent::RecordKept {
        state: RecordKind::Created,
    };
    let found = seen(&Event::Render(rendered));
    assert_eq!(found.level, Level::INFO);
    assert!(found.fields.contains(&"stack".to_owned()));
    let found = seen(&Event::Render(kept));
    assert_eq!(found.level, Level::INFO);
    assert!(found.fields.contains(&"state".to_owned()));
}

#[test]
fn install_decisions_are_info_with_the_stack() {
    let prepared = InstallEvent::Prepared {
        stack: stack(),
        files: Written::Changed,
        node: Joined::NewNode,
    };
    let skipped = InstallEvent::StartSkipped { stack: stack() };
    let started = InstallEvent::Started { stack: stack() };
    for event in [prepared, skipped, started] {
        let found = seen(&Event::Install(event));
        assert_eq!(found.level, Level::INFO);
        assert!(found.fields.contains(&"stack".to_owned()));
    }
}

/// A function returning one sample of every variant of an event enum. The samples and an
/// exhaustive match come from one list, so a new variant does not compile until it is listed.
macro_rules! every {
    ($name:ident, $kind:ident, $wrap:ident, $($variant:ident { $($field:ident: $value:expr),* }),+) => {
        #[cfg(test)]
        fn $name() -> Vec<Event> {
            let listed = |event: &$kind| match event {
                $($kind::$variant { .. })|+ => {}
            };
            let samples = vec![$($kind::$variant { $($field: $value),* }),+];
            samples.iter().for_each(listed);
            samples.into_iter().map(Event::$wrap).collect()
        }
    };
}

#[cfg(test)]
fn host() -> HostName {
    HostName::new("alpha").unwrap()
}

#[cfg(test)]
fn node() -> NodeLabel {
    NodeLabel::new("app").unwrap()
}

every!(
    every_reconcile,
    ReconcileEvent,
    Reconcile,
    Deployed {
        directory: directory()
    },
    DeployFailed {
        directory: directory()
    },
    Rejected {
        directory: directory(),
        violations: Count::new(1)
    },
    PurgeRefused {
        directory: directory(),
        reason: TombstoneError::Reserved
    },
    PurgeDeferred {
        directory: directory()
    },
    NodeHeld {
        directory: directory(),
        node: node()
    },
    Purged {
        directory: directory(),
        outcome: PurgeKind::Purged
    },
    SweepSkipped {
        cause: SweepSkip::Scoped
    },
    Swept {
        projects: Count::new(1)
    },
    Recovered {
        directory: directory()
    },
    RecoveryFailed {
        directory: directory()
    }
);

every!(
    every_look,
    LookEvent,
    Look,
    Loaded {
        commit: commit(),
        rejected: Count::new(1)
    },
    Unloadable {
        commit: commit(),
        violations: Count::new(1)
    },
    Unreachable {}
);

every!(
    every_sync,
    SyncEvent,
    Sync,
    Skipped {
        host: host(),
        kind: SkipKind::Running
    },
    Recorded { host: host() },
    Failed {
        host: host(),
        kind: FailureKind::Timeout
    }
);

every!(
    every_install,
    InstallEvent,
    Install,
    Prepared {
        stack: stack(),
        files: Written::Changed,
        node: Joined::NewNode
    },
    StartSkipped { stack: stack() },
    Started { stack: stack() }
);

every!(
    every_render,
    RenderEvent,
    Render,
    Rendered {
        stack: stack(),
        files: Written::Changed
    },
    RecordKept {
        state: RecordKind::Created
    }
);

every!(
    every_approval,
    ApprovalEvent,
    Approval,
    Waiting {
        host: host(),
        stack: stack(),
        node: node(),
        kind: Approval::Routes
    }
);

every!(
    every_tailnet,
    TailnetEvent,
    Tailnet,
    MintFailed {
        host: host(),
        stack: stack(),
        node: node(),
        cause: TailnetCause::TagDenied
    },
    PurgeFailed {
        host: host(),
        node: node(),
        cause: TailnetCause::TagDenied
    },
    Retagged {
        host: host(),
        stack: stack(),
        node: node()
    },
    TagsNotAllowed {
        host: host(),
        stack: stack(),
        node: node()
    },
    RetagFailed {
        host: host(),
        stack: stack(),
        node: node(),
        cause: TailnetCause::TagDenied
    },
    DevicesUnread {
        cause: TailnetCause::TagDenied
    },
    ApprovalsUnread {
        cause: TailnetCause::TagDenied
    }
);

every!(every_update, UpdateEvent, Updates, AwaitingCommit {});

#[cfg(test)]
fn every_event() -> Vec<Event> {
    // A new kind of event does not compile until it is matched here; give it an `every!` list.
    let listed = |event: &Event| match event {
        Event::Reconcile(_)
        | Event::Look(_)
        | Event::Sync(_)
        | Event::Install(_)
        | Event::Render(_)
        | Event::Approval(_)
        | Event::Tailnet(_)
        | Event::Updates(_) => {}
    };
    let lists = [
        every_reconcile,
        every_look,
        every_sync,
        every_install,
        every_render,
        every_approval,
        every_tailnet,
        every_update,
    ];
    let events: Vec<Event> = lists.iter().flat_map(|list| list()).collect();
    events.iter().for_each(listed);
    events
}

/// A log line as one row of the table: message, level and sorted field names.
#[cfg(test)]
fn row(message: &str, level: &str, mut fields: Vec<String>) -> String {
    fields.sort();
    format!("{message} | {level} | {}", fields.join(", "))
}

/// The backticked names of a `Fields` cell, leaving out what its parentheses explain.
#[cfg(test)]
fn documented_fields(cell: &str) -> Vec<String> {
    let outside = cell
        .split('(')
        .enumerate()
        .map(|(index, part)| match index {
            0 => part,
            _ => part.split_once(')').map_or("", |(_, after)| after),
        });
    let names = outside.collect::<String>();
    names
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
fn documented_row(line: &str) -> String {
    let mut cells = line.trim_matches('|').split('|').map(str::trim);
    let (message, level) = (cells.next().unwrap(), cells.next().unwrap());
    row(message, level, documented_fields(cells.next().unwrap()))
}

#[test]
fn the_event_table_of_the_logging_document_is_what_the_adapter_writes() {
    let document = include_str!("../../../docs/logging.md");
    let section = document.split_once("## Events").unwrap().1;
    let section = section.split_once("## Spans").unwrap().0;
    let rows = section.lines().filter(|line| line.starts_with('|')).skip(2);
    let documented: BTreeSet<String> = rows.map(documented_row).collect();
    let logged: BTreeSet<String> = every_event()
        .iter()
        .map(|event| {
            let found = seen(event);
            let level = found.level.as_str().to_lowercase();
            row(&found.message, &level, found.fields)
        })
        .collect();
    let missing: Vec<_> = logged.difference(&documented).collect();
    let extra: Vec<_> = documented.difference(&logged).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "docs/logging.md is stale.\nnot in the table: {missing:#?}\nnot logged: {extra:#?}"
    );
}
