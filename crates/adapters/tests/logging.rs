//! The logging settings, and the events the tracing adapter writes for each decision.

use std::sync::{Arc, Mutex};

use aegis_adapters::logging::{Defaults, Format, LoggingError, Tracing, settings};
use aegis_application::{
    Count, Event, Events, FailureKind, InstallEvent, Joined, LookEvent, PurgeKind, ReconcileEvent,
    RecordKind, RenderEvent, SkipKind, SweepSkip, SyncEvent, Written,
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
    fields: Vec<String>,
}

#[cfg(test)]
#[derive(Default)]
struct Names(Vec<String>);

#[cfg(test)]
impl Visit for Names {
    fn record_debug(&mut self, field: &Field, _value: &dyn std::fmt::Debug) {
        self.0.push(field.name().to_owned());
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
            fields: names.0,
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
