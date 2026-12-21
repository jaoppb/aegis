//! The commands of an operator: `validate` on a checkout, and `status`, `diff`, `sync` and
//! `updates` against the controller.

use std::future::Future;
use std::io::Write;
use std::path::Path;

use aegis_adapters::api::VolumeRoute;
use aegis_adapters::api::{ApiClient, ClientError};
use aegis_adapters::operator::{
    self, Answer, Asker, CheckoutError, Consent, Identity, IdentityError, Plan, Rendered,
    RestoreError, Terms, Wanted, load_checkout_with,
};
use aegis_adapters::{BaseUrl, HostValueError, HostValues, Markers};
use aegis_api::version_1::{Problem, ProblemKind, SyncRequest};
use aegis_application::ControllerUrl;
use aegis_domain::HostName;

use crate::args::{EVENTS, Flags, HOST_VALUE, UsageError};

/// The environment variable that says where the controller is, when `--controller` does not.
pub const CONTROLLER_VAR: &str = "AEGIS_CONTROLLER";

/// A command could not complete.
#[derive(Debug, thiserror::Error)]
pub enum Failure {
    /// A flag is missing or invalid.
    #[error("{0}")]
    Usage(#[from] UsageError),
    /// The path is not a checkout of the repository.
    #[error("{0}")]
    Checkout(#[from] CheckoutError),
    /// A `--host-value` is not valid.
    #[error("{HOST_VALUE}: {0}")]
    HostValue(#[from] HostValueError),
    /// The controller could not be called.
    #[error("{}", describe(.0))]
    Controller(ClientError),
    /// The age identity cannot be used.
    #[error("{0}")]
    Identity(#[from] IdentityError),
    /// The restore could not complete.
    #[error("{0}")]
    Restore(#[from] RestoreError),
    /// The async runtime could not start.
    #[error("cannot start the async runtime")]
    Runtime,
}

/// A readable account of a failed call, with what to do about the usual causes.
pub(crate) fn describe(error: &ClientError) -> String {
    match error {
        ClientError::Refused(problem) => refused(problem),
        ClientError::Transport(cause) if cause.is_timeout() => {
            "the controller did not answer in time".to_owned()
        }
        ClientError::Transport(cause) if cause.is_connect() => {
            "cannot reach the controller: is this machine on the tailnet?".to_owned()
        }
        ClientError::Transport(_) => "the call to the controller failed".to_owned(),
        ClientError::TooLarge | ClientError::Undecodable => {
            "the controller answered something this client cannot read".to_owned()
        }
    }
}

/// What to do about a controller that does not admit this machine.
const NOT_ADMITTED: &str = "the controller refused this machine: your Tailscale login must be \
listed in AEGIS_OPERATORS on the controller";

/// What to do about a controller that does not answer to the name this machine dials.
const MISDIRECTED: &str = "the controller does not answer to the name in --controller: use its \
MagicDNS full or short name, or its tailnet IPv4 or IPv6 address";

/// What a refusal of the controller means to an operator: what to do when the caller is not
/// admitted, else the detail the controller gave. A controller older than 0.4.0 gives none, and
/// its status is read for the usual cause.
fn refused(problem: &Problem) -> String {
    match problem.kind() {
        ProblemKind::NotAdmitted => NOT_ADMITTED.to_owned(),
        ProblemKind::Misdirected => MISDIRECTED.to_owned(),
        ProblemKind::Unknown if problem.detail().is_empty() => refusal(problem.status()),
        _ => format!("the controller answered {problem}"),
    }
}

/// What a status a controller older than 0.4.0 answered means to an operator.
fn refusal(status: u16) -> String {
    match status {
        403 => NOT_ADMITTED.to_owned(),
        404 => "the controller answered 404: it has no agent for that host, or is an older version"
            .to_owned(),
        409 => {
            "the controller answered 409: no commit has loaded yet, or the newest commit cannot \
be read"
                .to_owned()
        }
        502 => "the controller answered 502: it cannot fetch the repository".to_owned(),
        503 => "the controller answered 503: it could not check this machine's identity".to_owned(),
        other => format!("the controller answered {other}"),
    }
}

/// The controller to call: `--controller`, or else `fallback` (the `AEGIS_CONTROLLER` variable).
fn controller_at(flags: &Flags, fallback: Option<String>) -> Result<BaseUrl, UsageError> {
    let given = flags.value("--controller").map(str::to_owned).or(fallback);
    let text = given.ok_or(UsageError::Required("--controller or AEGIS_CONTROLLER"))?;
    let url = ControllerUrl::new(text).map_err(|cause| UsageError::Invalid {
        flag: "--controller",
        cause,
    })?;
    Ok(BaseUrl::new(url.as_str()))
}

pub(crate) fn client(flags: &Flags) -> Result<ApiClient, Failure> {
    let base = controller_at(flags, std::env::var(CONTROLLER_VAR).ok())?;
    ApiClient::new(base).map_err(Failure::Controller)
}

pub(crate) fn block_on<Done>(call: impl Future<Output = Done>) -> Result<Done, Failure> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    runtime
        .map(|running| running.block_on(call))
        .map_err(|_| Failure::Runtime)
}

/// The path `validate` and `diff` read: the one given, or the current directory.
fn checkout_path(flags: &Flags) -> &Path {
    Path::new(flags.path().unwrap_or("."))
}

/// The checkout `validate` and `diff` read, with the host variables resolved from `--host-value`
/// and stand-ins for the others.
fn load(flags: &Flags) -> Result<aegis_application::Outcome, Failure> {
    let values = flags
        .values(HOST_VALUE)
        .try_fold(HostValues::none(), HostValues::with_pair)?;
    Ok(load_checkout_with(checkout_path(flags), &values)?)
}

/// `aegis validate [path]`: offline validation of a checkout.
///
/// # Errors
///
/// Returns a [`Failure`] when `path` is not a checkout of the repository.
pub fn validate(flags: &Flags) -> Result<Rendered, Failure> {
    let outcome = load(flags)?;
    Ok(aegis_adapters::operator::validate(&outcome))
}

/// How many recent events `aegis status` shows per host without `--events`.
const DEFAULT_EVENTS: usize = 5;

/// `aegis status`: the commit, the hosts and their stacks, as the controller reports them.
///
/// # Errors
///
/// Returns a [`Failure`] for a missing or invalid controller URL or a call that fails.
pub fn status(flags: &Flags) -> Result<Rendered, Failure> {
    let controller = client(flags)?;
    let events = events_shown(flags)?;
    let status = block_on(controller.controller_status_with(events))?;
    let status = status.map_err(Failure::Controller)?;
    crate::markers::status(&controller, &status)
}

/// How many recent events `status` shows per host: `--events`, or [`DEFAULT_EVENTS`].
fn events_shown(flags: &Flags) -> Result<usize, UsageError> {
    let Some(value) = flags.value(EVENTS) else {
        return Ok(DEFAULT_EVENTS);
    };
    value
        .parse()
        .map_err(|_| UsageError::Refused(format!("{EVENTS}: {value:?} is not a whole number")))
}

/// `aegis diff [path]`: the desired state of a checkout against what the hosts reported.
///
/// # Errors
///
/// Returns a [`Failure`] when `path` is not a checkout or the controller cannot be called.
pub fn diff(flags: &Flags) -> Result<Rendered, Failure> {
    let outcome = load(flags)?;
    let controller = client(flags)?;
    let status = block_on(controller.controller_status())?.map_err(Failure::Controller)?;
    Ok(aegis_adapters::operator::diff(&outcome, &status))
}

/// `aegis updates`: the newer images the controller found at its last look at the registries.
///
/// # Errors
///
/// Returns a [`Failure`] for a missing or invalid controller URL or a call that fails.
pub fn updates(flags: &Flags) -> Result<Rendered, Failure> {
    let controller = client(flags)?;
    let found = block_on(controller.updates())?.map_err(Failure::Controller)?;
    Ok(aegis_adapters::operator::updates(&found))
}

/// The host `--host` names, if it was given.
fn host_of(flags: &Flags) -> Result<Option<HostName>, UsageError> {
    let named = flags.value("--host").map(HostName::new);
    named.transpose().map_err(|cause| UsageError::Invalid {
        flag: "--host",
        cause,
    })
}

/// The request `--stack` asks for: one stack, or all of them.
fn request_of(flags: &Flags) -> Result<SyncRequest, UsageError> {
    let Some(stack) = flags.value("--stack") else {
        return Ok(SyncRequest::everything());
    };
    let valid = aegis_domain::StackName::new(stack);
    let stack = valid.map_err(|cause| UsageError::Invalid {
        flag: "--stack",
        cause,
    })?;
    Ok(SyncRequest::only(stack.as_str()))
}

/// `aegis sync [--host <name>] [--stack <name>]`: converge now, and say what the hosts did.
///
/// # Errors
///
/// Returns a [`Failure`] for an invalid flag or a call that fails.
pub fn sync(flags: &Flags) -> Result<Rendered, Failure> {
    let host = host_of(flags)?;
    let request = request_of(flags)?;
    let controller = client(flags)?;
    let answer = block_on(controller.sync(host.as_ref(), &request))?;
    let response = answer.map_err(Failure::Controller)?;
    Ok(aegis_adapters::operator::sync(&response))
}

/// Where `aegis install` puts the agent's state directory, when `--state` does not say.
const DEFAULT_STATE: &str = "/var/lib/aegis/state";

/// `aegis markers [--state DIR | --host NAME] [--clear STACK]`: list the commits the agent
/// rolled back, or forget the one of a stack, on this host or on `--host` through the controller.
///
/// # Errors
///
/// Returns a [`Failure`] for an invalid `--clear` or when the async runtime cannot start.
pub fn markers(flags: &Flags) -> Result<Rendered, Failure> {
    if let Some(host) = host_of(flags)? {
        return crate::markers::remote(flags, &host);
    }
    let state = flags.value("--state").unwrap_or(DEFAULT_STATE);
    let held = Markers::new(state);
    let Some(stack) = flags.value("--clear") else {
        return Ok(operator::markers(&block_on(held.list())?));
    };
    let project = crate::markers::project_of(stack)?;
    block_on(held.clear(&project))?;
    Ok(operator::cleared(&project))
}

/// The environment variable that names the age identity file, when `--identity` does not.
pub const IDENTITY_VAR: &str = "AEGIS_AGE_IDENTITY";

/// How long a restored stack may take to be healthy when `--wait-timeout` does not say.
const DEFAULT_WAIT: u64 = aegis_api::version_1::DEFAULT_WAIT_SECONDS;

/// The volume `--host`, `--stack` and `--volume` name.
fn volume_of(flags: &Flags) -> Result<VolumeRoute, UsageError> {
    let host = host_of(flags)?.ok_or(UsageError::Required("--host"))?;
    let stack = flags.required("--stack")?;
    let stack = aegis_domain::StackName::new(stack).map_err(|cause| UsageError::Invalid {
        flag: "--stack",
        cause,
    })?;
    let volume = aegis_domain::VolumeName::new(flags.required("--volume")?).map_err(|cause| {
        UsageError::Invalid {
            flag: "--volume",
            cause,
        }
    })?;
    Ok(VolumeRoute::new(host, stack, volume))
}

/// The seconds `--wait-timeout` asks for.
fn wait_of(flags: &Flags) -> Result<u64, UsageError> {
    let Some(text) = flags.value("--wait-timeout") else {
        return Ok(DEFAULT_WAIT);
    };
    let seconds = text.parse::<u64>().ok().filter(|count| *count > 0);
    seconds.ok_or(UsageError::Needs {
        flag: "--wait-timeout",
        other: "a number of seconds above zero",
    })
}

/// The age identity: `--identity`, or else `fallback` (the `AEGIS_AGE_IDENTITY` variable).
fn identity_of(flags: &Flags, fallback: Option<String>) -> Result<Identity, Failure> {
    let named = flags.value("--identity").map(str::to_owned).or(fallback);
    let path = named.ok_or(UsageError::Required("--identity or AEGIS_AGE_IDENTITY"))?;
    Ok(Identity::read(Path::new(&path))?)
}

/// Asks on the terminal, when there is one.
struct Terminal;

impl Asker for Terminal {
    fn confirm(&self, question: &str) -> Answer {
        let stdin = std::io::stdin();
        let asked = std::io::IsTerminal::is_terminal(&stdin).then(|| ask(&stdin, question));
        asked.unwrap_or(Answer::Nobody)
    }
}

fn ask(stdin: &std::io::Stdin, question: &str) -> Answer {
    let mut line = String::new();
    let shown = write!(std::io::stderr(), "{question} [y/N] ");
    let read = shown.and_then(|()| stdin.read_line(&mut line));
    match read {
        Ok(_) if line.trim().eq_ignore_ascii_case("y") => Answer::Confirmed,
        Ok(_) => Answer::Declined,
        Err(_) => Answer::Nobody,
    }
}

/// `aegis restore --host H --stack S --volume V`: restore a volume from a backup archive, or with
/// `--list` list the archives.
///
/// # Errors
///
/// Returns a [`Failure`] for an invalid flag, an identity that cannot be used, a restore the
/// operator declines or a call that fails.
pub fn restore(flags: &Flags) -> Result<Rendered, Failure> {
    let route = volume_of(flags)?;
    let controller = client(flags)?;
    if flags.has("--list") {
        return Ok(block_on(operator::list(&controller, &route))??);
    }
    let identity = identity_of(flags, std::env::var(IDENTITY_VAR).ok())?;
    let wanted = flags
        .value("--archive")
        .map_or(Wanted::Newest, Wanted::parse);
    let consent = if flags.has("--yes") {
        Consent::Given
    } else {
        Consent::Ask
    };
    let terms = Terms::waiting(wait_of(flags)?).consenting(consent);
    let plan = Plan::new(route, identity).taking(wanted).with_terms(terms);
    Ok(block_on(operator::restore(&controller, &plan, &Terminal))??)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::{Invocation, parse};

    #[test]
    fn a_misdirected_refusal_names_the_forms_the_controller_answers_to() {
        let problem = Problem::new(421, "Misdirected Request", ProblemKind::Misdirected);
        let text = refused(&problem);
        assert!(text.contains("MagicDNS") && text.contains("IPv4") && text.contains("IPv6"));
    }

    #[test]
    fn status_shows_five_events_per_host_unless_events_says_otherwise() {
        assert_eq!(events_shown(&flags("status")), Ok(5));
        assert_eq!(events_shown(&flags("status --events 12")), Ok(12));
        assert_eq!(events_shown(&flags("status --events 0")), Ok(0));
    }

    #[test]
    fn an_events_count_that_is_not_a_whole_number_is_refused() {
        let refused = events_shown(&flags("status --events many"));
        assert_eq!(
            refused,
            Err(UsageError::Refused(
                "--events: \"many\" is not a whole number".to_owned()
            ))
        );
    }

    fn flags(line: &str) -> Flags {
        let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        match parse(&words) {
            Ok(
                Invocation::Status(flags)
                | Invocation::Sync(flags)
                | Invocation::Updates(flags)
                | Invocation::Restore(flags)
                | Invocation::Markers(flags)
                | Invocation::Diff(flags)
                | Invocation::Validate(flags),
            ) => flags,
            other => panic!("not an operator command: {other:?}"),
        }
    }

    fn state_with_a_marker(name: &str) -> std::path::PathBuf {
        let root =
            std::env::temp_dir().join(format!("aegis-cli-markers-{}-{name}", std::process::id()));
        block_on(tokio::fs::remove_dir_all(&root)).unwrap().ok();
        block_on(tokio::fs::create_dir_all(&root)).unwrap().unwrap();
        let text = "rolled_back = \"abcdef1\"\nkind = \"rollback\"\nreason = \"unhealthy\"\n";
        block_on(tokio::fs::write(root.join("aegis-web.toml"), text))
            .unwrap()
            .unwrap();
        root
    }

    #[test]
    fn markers_lists_what_the_agent_holds_back() {
        let root = state_with_a_marker("list");
        let line = format!("markers --state {}", root.display());
        let shown = markers(&flags(&line)).unwrap();
        assert!(shown.text().contains("aegis-web  rollback  abcdef1"));
    }

    #[test]
    fn markers_clear_forgets_the_marker_of_the_stack() {
        let root = state_with_a_marker("clear");
        let line = format!("markers --state {} --clear web", root.display());
        markers(&flags(&line)).unwrap();
        assert!(!root.join("aegis-web.toml").exists());
    }

    #[test]
    fn markers_clear_refuses_a_name_that_is_not_a_stack() {
        assert!(markers(&flags("markers --clear ../x")).is_err());
    }

    #[test]
    fn a_refusal_reads_as_the_detail_the_controller_gave() {
        let unready = Problem::new(409, "Conflict", ProblemKind::NotReady);
        let said = refused(&unready.saying("no commit has loaded yet"));
        assert_eq!(
            said,
            "the controller answered 409 Conflict: no commit has loaded yet"
        );
        assert!(!said.contains('{'), "the raw body is never printed");
    }

    #[test]
    fn a_caller_that_is_not_admitted_is_told_about_the_operators() {
        let denied = Problem::new(403, "Forbidden", ProblemKind::NotAdmitted);
        assert!(refused(&denied.saying("the caller is not admitted")).contains("AEGIS_OPERATORS"));
    }

    #[test]
    fn a_refusal_of_an_older_controller_is_read_by_its_status() {
        let bare = Problem::new(409, "Conflict", ProblemKind::Unknown);
        assert!(refused(&bare).contains("no commit has loaded"));
        let plain = bare.saying("the stack does not declare that volume");
        assert!(refused(&plain).contains("the stack does not declare that volume"));
    }

    #[test]
    fn the_usual_refusals_say_what_to_do() {
        assert!(refusal(403).contains("AEGIS_OPERATORS"));
        assert!(refusal(409).contains("no commit has loaded"));
        assert_eq!(refusal(418), "the controller answered 418");
    }

    #[test]
    fn the_flag_wins_over_the_variable() {
        let flags = flags("status --controller https://flag:7480");
        let base = controller_at(&flags, Some("https://env:7480".to_owned())).unwrap();
        assert_eq!(base, BaseUrl::new("https://flag:7480"));
    }

    #[test]
    fn the_variable_is_the_fallback() {
        let base = controller_at(&flags("status"), Some("https://env:7480".to_owned())).unwrap();
        assert_eq!(base, BaseUrl::new("https://env:7480"));
    }

    #[test]
    fn no_controller_at_all_is_a_usage_error() {
        let error = controller_at(&flags("status"), None).unwrap_err();
        assert_eq!(
            error,
            UsageError::Required("--controller or AEGIS_CONTROLLER")
        );
    }

    #[test]
    fn a_controller_that_is_not_a_url_is_refused() {
        let error = controller_at(&flags("status --controller nope"), None).unwrap_err();
        assert!(matches!(
            error,
            UsageError::Invalid {
                flag: "--controller",
                ..
            }
        ));
    }

    #[test]
    fn a_host_and_a_stack_must_be_names() {
        assert!(host_of(&flags("sync --host ../x")).is_err());
        assert!(request_of(&flags("sync --stack ../x")).is_err());
        assert_eq!(host_of(&flags("sync")).unwrap(), None);
        assert_eq!(
            request_of(&flags("sync")).unwrap(),
            SyncRequest::everything()
        );
        let request = request_of(&flags("sync --stack web")).unwrap();
        assert_eq!(request, SyncRequest::only("web"));
    }

    #[test]
    fn a_restore_names_the_host_the_stack_and_the_volume() {
        let all = flags("restore --host h --stack web --volume data");
        assert!(volume_of(&all).is_ok());
        assert!(volume_of(&flags("restore --host h --stack web")).is_err());
        assert!(volume_of(&flags("restore --host h --stack ../x --volume data")).is_err());
    }

    #[test]
    fn the_wait_defaults_and_must_be_a_positive_number() {
        assert_eq!(wait_of(&flags("restore")).unwrap(), DEFAULT_WAIT);
        assert_eq!(wait_of(&flags("restore --wait-timeout 60")).unwrap(), 60);
        assert!(wait_of(&flags("restore --wait-timeout 0")).is_err());
        assert!(wait_of(&flags("restore --wait-timeout soon")).is_err());
    }

    #[test]
    fn a_restore_without_an_identity_says_where_to_give_one() {
        let missing = identity_of(&flags("restore"), None).unwrap_err();
        assert!(missing.to_string().contains("AEGIS_AGE_IDENTITY"));
        let unreadable = identity_of(&flags("restore"), Some("/nonexistent/key".to_owned()));
        assert!(unreadable.is_err());
    }
}
