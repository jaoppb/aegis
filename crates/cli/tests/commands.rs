//! The commands end to end: the arguments in, the text and the exit code out, against a fake
//! controller on a real socket.

use std::path::PathBuf;

use aegis::exit::Exit;
use aegis::run;
use aegis_api::version_1::{
    Agent, Confirmation, ControllerStatus, FLEET_PATH, HOST_MARKER_PATH, HOST_MARKERS_PATH,
    HostStatus, HostSync, MarkerCause, MarkerKind, MarkerListing, MarkerStatus, SYNCS_PATH,
    ServiceUpdate, StackState, StackStatus, StatusReport, SyncResponse, TargetStatus, UPDATES_PATH,
    UpdateKind, UpdateOutcome, UpdateSite, UpdatesStatus,
};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};

/// The URL of a local port that stays bound, never listens and so refuses every connection: a
/// released port could be taken by another test's server before the command connects.
#[cfg(test)]
fn refused() -> String {
    static RESERVED: std::sync::Mutex<Vec<tokio::net::TcpSocket>> =
        std::sync::Mutex::new(Vec::new());
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket
        .bind(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
        .unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    RESERVED.lock().unwrap().push(socket);
    url
}

#[cfg(test)]
fn words(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_owned).collect()
}

/// Run the server of `routes` on a runtime of this thread, once it has told where it listens.
#[cfg(test)]
async fn listen(routes: Router, sender: std::sync::mpsc::Sender<std::net::SocketAddr>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    sender.send(listener.local_addr().unwrap()).unwrap();
    axum::serve(listener, routes).await.unwrap();
}

#[cfg(test)]
fn serve_forever(routes: Router, sender: std::sync::mpsc::Sender<std::net::SocketAddr>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(listen(routes, sender));
}

/// Serve `routes` on a free local port from a thread of its own, and say where.
#[cfg(test)]
fn serve(routes: Router) -> String {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || serve_forever(routes, sender));
    format!("http://{}", receiver.recv().unwrap())
}

#[cfg(test)]
fn stack(state: StackState) -> StackStatus {
    StackStatus::new("hosts/h/web", state, Vec::new())
}

#[cfg(test)]
fn status_of(state: StackState) -> ControllerStatus {
    let report = StatusReport::new("h", "abc1234", vec![stack(state)]);
    let host = HostStatus::new("h", Agent::Mapped, Confirmation::Confirmed).with_report(report);
    ControllerStatus::new(Some(TargetStatus::new("abc1234", Vec::new())), vec![host])
}

#[cfg(test)]
fn controller_with(state: StackState) -> String {
    let status = status_of(state);
    let sync = SyncResponse::new(vec![HostSync::done(
        "h",
        StatusReport::new("h", "abc1234", vec![stack(state)]),
    )]);
    let routes = Router::new()
        .route(FLEET_PATH, get(move || async move { Json(status) }))
        .route(SYNCS_PATH, post(move || async move { Json(sync) }));
    serve(routes)
}

#[cfg(test)]
fn repo(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("aegis-cli-{}-{name}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    for (path, text) in files {
        let target = root.join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, text).unwrap();
    }
    root
}

#[cfg(test)]
const COMPOSE: &str = "services:\n  web:\n    image: nginx:1.27\n";

#[test]
fn validate_exits_zero_on_a_clean_checkout() {
    let root = repo("clean", &[("hosts/h/web/compose.yaml", COMPOSE)]);
    let output = run(&words(&format!("validate {}", root.display())));
    assert_eq!(output.exit(), Exit::Clean);
    assert_eq!(output.out(), "ok: 1 stacks\n");
}

#[test]
fn validate_exits_one_when_a_stack_is_rejected() {
    let root = repo("broken", &[("hosts/h/broken/readme", "no compose")]);
    let output = run(&words(&format!("validate {}", root.display())));
    assert_eq!(output.exit(), Exit::Found);
    assert!(output.out().contains("invalid hosts/h/broken"));
}

#[cfg(test)]
const ROOTLESS: &str = "services:\n  agent:\n    image: x\n    volumes:\n      - ${AEGIS_HOST_HOME}/.local/share/docker:/data\n      - ${AEGIS_HOST_DOCKER_SOCKET}:/var/run/docker.sock\n";

#[test]
fn validate_accepts_host_variables_in_mount_sources_without_a_host() {
    let root = repo("host-vars", &[("hosts/h/web/compose.yaml", ROOTLESS)]);
    let output = run(&words(&format!("validate {}", root.display())));
    assert_eq!(output.exit(), Exit::Clean, "{}", output.out());
}

#[test]
fn validate_checks_the_path_a_host_value_resolves_to() {
    let root = repo("host-value", &[("hosts/h/web/compose.yaml", ROOTLESS)]);
    let line = format!(
        "validate {} --host-value AEGIS_HOST_HOME=/home/jao --host-value AEGIS_HOST_UID=1001",
        root.display()
    );
    assert_eq!(run(&words(&line)).exit(), Exit::Clean);
}

#[test]
fn validate_rejects_a_host_value_that_is_not_an_absolute_path() {
    let root = repo("bad-host-value", &[("hosts/h/web/compose.yaml", ROOTLESS)]);
    let output = run(&words(&format!(
        "validate {} --host-value AEGIS_HOST_HOME=jao",
        root.display()
    )));
    assert_eq!(output.exit(), Exit::Failed);
    assert!(output.err().contains("AEGIS_HOST_HOME"), "{}", output.err());
}

#[test]
fn validate_rejects_a_stack_whose_resolved_mount_climbs_out() {
    let escaping =
        "services:\n  a:\n    image: x\n    volumes:\n      - ${AEGIS_HOST_HOME}/../etc:/data\n";
    let root = repo("escaping", &[("hosts/h/web/compose.yaml", escaping)]);
    let output = run(&words(&format!("validate {}", root.display())));
    assert_eq!(output.exit(), Exit::Found);
}

#[test]
fn validate_rejects_a_host_variable_that_does_not_exist() {
    let typo = "services:\n  a:\n    image: x\n    volumes:\n      - ${AEGIS_HOST_HOM}/x:/data\n";
    let root = repo("typo", &[("hosts/h/web/compose.yaml", typo)]);
    let output = run(&words(&format!("validate {}", root.display())));
    assert_eq!(output.exit(), Exit::Found);
    assert!(output.out().contains("AEGIS_HOST_HOM"), "{}", output.out());
}

#[test]
fn validate_exits_two_when_the_path_cannot_be_read() {
    let output = run(&words("validate /nonexistent/aegis-checkout"));
    assert_eq!(output.exit(), Exit::Failed);
    assert!(output.err().contains("is not a directory"));
}

#[test]
fn a_bad_command_line_exits_two_and_prints_the_usage() {
    let output = run(&words("frobnicate"));
    assert_eq!(output.exit(), Exit::Failed);
    assert!(
        output
            .err()
            .contains("unrecognized subcommand 'frobnicate'")
    );
    assert!(output.err().contains("--help"));
}

#[test]
fn the_exit_codes_are_in_the_usage() {
    let output = run(&words("help"));
    assert_eq!(output.exit(), Exit::Clean);
    assert!(
        output
            .out()
            .contains("0 clean, 1 a check found something, 2")
    );
}

#[test]
fn status_exits_zero_when_every_host_is_confirmed_and_running() {
    let url = controller_with(StackState::Running);
    let output = run(&words(&format!("status --controller {url}")));
    assert_eq!(output.exit(), Exit::Clean);
    assert!(output.out().contains("target abc1234"));
}

#[test]
fn status_exits_one_when_a_stack_failed() {
    let url = controller_with(StackState::Failed);
    let output = run(&words(&format!("status --controller {url}")));
    assert_eq!(output.exit(), Exit::Found);
}

#[test]
fn status_exits_two_when_the_controller_refuses_the_caller_and_says_why() {
    let routes = Router::new().route(FLEET_PATH, get(|| async { StatusCode::FORBIDDEN }));
    let url = serve(routes);
    let output = run(&words(&format!("status --controller {url}")));
    assert_eq!(output.exit(), Exit::Failed);
    assert!(output.err().contains("AEGIS_OPERATORS"));
}

#[test]
fn status_exits_two_when_the_controller_cannot_be_reached() {
    let output = run(&words(&format!("status --controller {}", refused())));
    assert_eq!(output.exit(), Exit::Failed);
    assert!(output.err().contains("cannot reach the controller"));
}

#[test]
fn diff_exits_zero_when_the_hosts_run_what_the_checkout_declares() {
    let root = repo("diff-same", &[("hosts/h/web/compose.yaml", COMPOSE)]);
    let url = controller_with(StackState::Running);
    let output = run(&words(&format!(
        "diff {} --controller {url}",
        root.display()
    )));
    assert_eq!(output.exit(), Exit::Clean);
    assert!(output.out().contains("hosts/h/web  same"));
}

#[test]
fn diff_exits_one_when_a_declared_stack_is_not_running() {
    let root = repo("diff-failed", &[("hosts/h/web/compose.yaml", COMPOSE)]);
    let url = controller_with(StackState::Failed);
    let output = run(&words(&format!(
        "diff {} --controller {url}",
        root.display()
    )));
    assert_eq!(output.exit(), Exit::Found);
}

#[test]
fn diff_exits_two_before_calling_the_controller_when_the_path_is_wrong() {
    let line = format!(
        "diff /nonexistent/aegis-checkout --controller {}",
        refused()
    );
    let output = run(&words(&line));
    assert_eq!(output.exit(), Exit::Failed);
    assert!(output.err().contains("is not a directory"));
}

#[test]
fn sync_exits_zero_when_every_stack_runs_after_it() {
    let url = controller_with(StackState::Running);
    let output = run(&words(&format!("sync --controller {url}")));
    assert_eq!(output.exit(), Exit::Clean);
    assert!(output.out().contains("h: at abc1234"));
}

#[test]
fn sync_exits_one_when_a_stack_failed_to_deploy() {
    let url = controller_with(StackState::Failed);
    let output = run(&words(&format!("sync --controller {url}")));
    assert_eq!(output.exit(), Exit::Found);
}

#[test]
fn sync_exits_two_when_the_controller_has_no_commit_to_sync_to() {
    let routes = Router::new().route(SYNCS_PATH, post(|| async { StatusCode::CONFLICT }));
    let url = serve(routes);
    let output = run(&words(&format!("sync --controller {url}")));
    assert_eq!(output.exit(), Exit::Failed);
    assert!(output.err().contains("409"));
}

#[test]
fn sync_exits_two_for_a_bad_host_before_calling_anything() {
    let output = run(&words(&format!(
        "sync --host ../x --controller {}",
        refused()
    )));
    assert_eq!(output.exit(), Exit::Failed);
    assert!(output.err().contains("--host"));
}

#[cfg(test)]
fn controller_with_update(kind: UpdateKind, detail: &str) -> String {
    let outcome = UpdateOutcome::new(kind).with_detail(detail);
    let service = ServiceUpdate::new(
        UpdateSite::new("h", "web", "web"),
        Some("nginx:1.27".to_owned()),
        outcome,
    );
    let status = UpdatesStatus::new(5, vec![service]);
    let routes = Router::new().route(UPDATES_PATH, get(move || async move { Json(status) }));
    serve(routes)
}

#[test]
fn updates_exits_one_and_names_the_newer_tag() {
    let url = controller_with_update(UpdateKind::NewerTag, "1.28.0");
    let output = run(&words(&format!("updates --controller {url}")));
    assert_eq!(output.exit(), Exit::Found);
    assert!(
        output
            .out()
            .contains("h/web/web  nginx:1.27  newer tag: 1.28.0")
    );
}

#[test]
fn updates_exits_zero_when_everything_is_up_to_date() {
    let url = controller_with_update(UpdateKind::UpToDate, "");
    let output = run(&words(&format!("updates --controller {url}")));
    assert_eq!(output.exit(), Exit::Clean);
}

#[test]
fn updates_exits_two_when_the_controller_refuses_the_caller() {
    let routes = Router::new().route(UPDATES_PATH, get(|| async { StatusCode::FORBIDDEN }));
    let url = serve(routes);
    let output = run(&words(&format!("updates --controller {url}")));
    assert_eq!(output.exit(), Exit::Failed);
    assert!(output.err().contains("AEGIS_OPERATORS"));
}

#[test]
fn the_version_commands_print_the_release_of_the_binary() {
    for line in ["version", "--version", "-V"] {
        let output = run(&words(line));
        assert_eq!(
            output.out(),
            format!("aegis {}\n", aegis::VERSION),
            "{line}"
        );
        assert_eq!(output.exit(), Exit::Clean, "{line}");
    }
}

#[test]
fn install_refuses_an_image_tag_that_is_not_the_version_of_the_binary() {
    for name in ["install", "bootstrap"] {
        let line = format!("{name} --repo r --host h --controller http://c --image-tag 9.9.9");
        let output = run(&words(&line));
        assert_eq!(output.exit(), Exit::Failed, "{name}");
        assert!(
            output.err().contains("--allow-image-tag-mismatch"),
            "{name}"
        );
    }
}

#[test]
fn bootstrap_warns_on_standard_error_that_it_is_the_old_name_of_install() {
    let line = "bootstrap --repo r --host h --controller http://c --image-tag 9.9.9";
    let output = run(&words(line));
    assert!(output.err().contains("deprecated, use `aegis install`"));
    assert!(output.err().contains("v0.5.0"));
}

#[test]
fn install_does_not_warn_about_a_deprecation() {
    let line = "install --repo r --host h --controller http://c --image-tag 9.9.9";
    assert!(!run(&words(line)).err().contains("deprecated"));
}

#[test]
fn the_help_the_completions_and_the_man_pages_list_install_and_not_the_deprecated_bootstrap() {
    let help = run(&words("--help"));
    assert!(help.out().contains("install"));
    assert!(!help.out().contains("bootstrap"));
    let scripts = ["bash", "zsh", "fish"].map(|shell| run(&words(&format!("completions {shell}"))));
    for script in &scripts {
        assert!(script.out().contains("install"));
        assert!(!script.out().contains("bootstrap"));
    }
}

#[test]
fn the_man_pages_have_one_for_install_and_none_for_the_deprecated_bootstrap() {
    let directory = std::env::temp_dir().join(format!("aegis-man-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let line = format!("man --dir {}", directory.display());
    assert_eq!(run(&words(&line)).exit(), Exit::Clean);
    assert!(directory.join("aegis-install.1").exists());
    assert!(!directory.join("aegis-bootstrap.1").exists());
    std::fs::remove_dir_all(&directory).unwrap();
}

const COMMANDS: [&str; 7] = [
    "install",
    "validate",
    "status",
    "diff",
    "sync",
    "completions",
    "man",
];

const FLAGS: [&str; 5] = [
    "--controller",
    "--with-controller",
    "--allow-image-tag-mismatch",
    "--stack",
    "--ssh-key-dir",
];

fn lacking(script: &str) -> Vec<&'static str> {
    let flags = FLAGS.map(|flag| flag.trim_start_matches("--"));
    COMMANDS
        .into_iter()
        .chain(flags)
        .filter(|word| !script.contains(word))
        .collect()
}

#[test]
fn the_completions_of_every_shell_name_every_command_and_flag() {
    let scripts = ["bash", "zsh", "fish"].map(|shell| run(&words(&format!("completions {shell}"))));
    assert!(scripts.iter().all(|each| each.exit() == Exit::Clean));
    let missing: Vec<_> = scripts.iter().map(|each| lacking(each.out())).collect();
    assert!(missing.iter().all(Vec::is_empty), "{missing:?}");
}

#[test]
fn completions_for_an_unknown_shell_exit_two() {
    let output = run(&words("completions powershell"));
    assert_eq!(output.exit(), Exit::Failed);
    assert!(output.err().contains("powershell"));
}

fn page_lacking_a_title(directory: &std::path::Path) -> Vec<String> {
    let pages = COMMANDS.map(|name| format!("aegis-{name}.1"));
    std::iter::once("aegis.1".to_owned())
        .chain(pages)
        .filter(|page| {
            !std::fs::read_to_string(directory.join(page)).is_ok_and(|text| text.contains(".TH"))
        })
        .collect()
}

#[test]
fn man_writes_a_page_for_aegis_and_for_every_command() {
    let directory = std::env::temp_dir().join(format!("aegis-man-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let output = run(&words(&format!("man --dir {}", directory.display())));
    assert_eq!(output.exit(), Exit::Clean);
    assert_eq!(page_lacking_a_title(&directory), Vec::<String>::new());
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn man_without_a_directory_exits_two() {
    let output = run(&words("man"));
    assert_eq!(output.exit(), Exit::Failed);
    assert!(output.err().contains("--dir"));
}

#[cfg(test)]
fn held_back() -> MarkerListing {
    let marker = MarkerStatus::new(
        "aegis-web",
        "abcdef1",
        MarkerKind::Rollback,
        MarkerCause::Unhealthy,
    );
    MarkerListing::new(vec![marker])
}

#[cfg(test)]
fn controller_holding_back() -> String {
    let status = status_of(StackState::Running);
    let routes = Router::new()
        .route(FLEET_PATH, get(move || async move { Json(status) }))
        .route(HOST_MARKERS_PATH, get(|| async { Json(held_back()) }))
        .route(
            HOST_MARKER_PATH,
            delete(|| async { StatusCode::NO_CONTENT }),
        );
    serve(routes)
}

#[test]
fn status_shows_the_markers_of_a_host_and_exits_one() {
    let url = controller_holding_back();
    let output = run(&words(&format!("status --controller {url}")));
    assert_eq!(output.exit(), Exit::Found);
    assert!(
        output.out().contains(
            "markers\n  h  aegis-web  rollback  abcdef1  the new containers were not healthy"
        ),
        "{}",
        output.out()
    );
}

#[test]
fn status_shows_no_markers_section_when_no_host_holds_a_commit_back() {
    let routes = Router::new()
        .route(
            FLEET_PATH,
            get(|| async { Json(status_of(StackState::Running)) }),
        )
        .route(
            HOST_MARKERS_PATH,
            get(|| async { Json(MarkerListing::new(Vec::new())) }),
        );
    let output = run(&words(&format!("status --controller {}", serve(routes))));
    assert_eq!(output.exit(), Exit::Clean);
    assert!(!output.out().contains("markers"), "{}", output.out());
}

#[test]
fn status_says_a_host_whose_markers_cannot_be_read_and_stays_clean() {
    let url = controller_with(StackState::Running);
    let output = run(&words(&format!("status --controller {url}")));
    assert_eq!(output.exit(), Exit::Clean);
    assert!(
        output.out().contains("h: markers unavailable"),
        "{}",
        output.out()
    );
}

#[test]
fn markers_with_a_host_lists_the_markers_through_the_controller() {
    let url = controller_holding_back();
    let output = run(&words(&format!("markers --host h --controller {url}")));
    assert_eq!(output.exit(), Exit::Found);
    assert!(
        output.out().contains("aegis-web  rollback  abcdef1"),
        "{}",
        output.out()
    );
}

#[test]
fn markers_clear_with_a_host_clears_the_marker_through_the_controller() {
    let url = controller_holding_back();
    let output = run(&words(&format!(
        "markers --host h --clear web --controller {url}"
    )));
    assert_eq!(output.exit(), Exit::Clean, "{}", output.err());
    assert!(output.out().contains("aegis-web"), "{}", output.out());
}
