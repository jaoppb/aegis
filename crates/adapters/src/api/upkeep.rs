//! What the agent does between reconciles to keep its stacks' volumes backed up: the duty, what it
//! remembers of the last round, and the report it pushes when the standing of a backup changes.

use aegis_api::version_1::StatusReport;
use aegis_application::{Duty, Failures, Round, StackBackups};
use tokio::sync::Mutex;

use super::watching::Watch;
use super::wire::with_backups;
use crate::{DockerBackup, FsVault, SystemCalendar};

/// The backups the agent makes: Docker copies the volumes, the filesystem keeps the archives.
pub(super) type Tending = Duty<DockerBackup, FsVault, SystemCalendar>;

/// What the last round found and the last report of a reconcile.
#[derive(Default)]
struct Memory {
    failures: Failures,
    backups: StackBackups,
    report: Option<StatusReport>,
}

/// The backup duty and what the agent remembers for it.
pub(super) struct Upkeep {
    duty: Tending,
    memory: Mutex<Memory>,
    watch: Option<Watch>,
}

impl Upkeep {
    pub(super) fn new(duty: Tending) -> Self {
        Self {
            duty,
            memory: Mutex::new(Memory::default()),
            watch: None,
        }
    }

    /// The same upkeep that also probes Docker for stacks changed outside Aegis.
    pub(super) fn watching(self, watch: Watch) -> Self {
        Self {
            watch: Some(watch),
            ..self
        }
    }

    /// `report` with what the last probe found.
    async fn drifted(&self, report: StatusReport) -> StatusReport {
        match &self.watch {
            Some(watch) => watch.apply(report).await,
            None => report,
        }
    }

    /// Remember the `report` of a reconcile and give it back with the standing of the backups.
    pub(super) async fn annotate(&self, report: StatusReport) -> StatusReport {
        let mut memory = self.memory.lock().await;
        let annotated = with_backups(&report, &memory.backups);
        memory.report = Some(report);
        drop(memory);
        self.drifted(annotated).await
    }

    /// One probe of Docker. The report to push, when what it found changed since the probe before
    /// and a reconcile has reported.
    pub(super) async fn look(&self) -> Option<StatusReport> {
        let watch = self.watch.as_ref()?;
        let current = self.current().await?;
        let changed = watch.look(&current).await;
        let pushed = watch.apply(current).await;
        changed.then_some(pushed)
    }

    /// The last report of a reconcile, with the standing of the backups now.
    async fn current(&self) -> Option<StatusReport> {
        let memory = self.memory.lock().await;
        let report = memory.report.as_ref()?;
        Some(with_backups(report, &memory.backups))
    }

    /// One round of the duty. The report to push, when the standing of a backup changed since the
    /// round before and a reconcile has reported.
    pub(super) async fn tend(&self) -> Option<StatusReport> {
        let failures = self.memory.lock().await.failures.clone();
        let round = self.duty.tend(&failures).await;
        self.remember(round).await
    }

    async fn remember(&self, round: Round) -> Option<StatusReport> {
        let mut memory = self.memory.lock().await;
        let changed = memory.backups != *round.backups();
        memory.failures = round.failures().clone();
        memory.backups = round.backups().clone();
        let shown = memory.report.as_ref().filter(|_| changed);
        let pushed = shown.map(|report| with_backups(report, &memory.backups));
        drop(memory);
        match pushed {
            Some(report) => Some(self.drifted(report).await),
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use aegis_api::version_1::{ServiceDrift, ServiceDriftKind, StackState, StackStatus};
    use aegis_application::{Backups, Probe, Repository};
    use aegis_domain::{HostName, HostPath};

    use super::*;
    use crate::fake_engine::{FakeEngine, Received, Reply, container};
    use crate::temp_root::TempRoot;
    use crate::{DockerCensus, FingerprintFiles, FsRepo, HostValues, SerdeStackParser, SopsCheck};

    const COMPOSE: &str = "services:\n  app:\n    image: busybox:1\n    volumes:\n      - data:/data\nvolumes:\n  data: {}\n";

    /// A checkout with one stack that backs `data` up with a Docker that is not there.
    /// An upkeep with the scratch paths it reads, which are removed with it.
    struct Kept {
        upkeep: Upkeep,
        scratch: Vec<TempRoot>,
        _volumes: FakeEngine,
        daemon: Option<FakeEngine>,
    }

    async fn upkeep(name: &str) -> Kept {
        upkeep_probing(name, "/nonexistent/aegis-docker.sock").await
    }

    fn repository_of(root: &std::path::Path) -> Repository {
        Repository::new(
            FsRepo::new(root.join("checkout")),
            SerdeStackParser::new(HostValues::none()),
            SopsCheck,
        )
    }

    /// The vault stack of the checkout, with a backup policy that keeps its archives under `root`.
    async fn write_stack(root: &std::path::Path) {
        let stack = root.join("checkout/hosts/box/vault");
        tokio::fs::create_dir_all(&stack).await.unwrap();
        let compose = stack.join("compose.yaml");
        tokio::fs::write(compose, COMPOSE).await.unwrap();
        let policy = format!(
            "[backup]\nvolumes = [\"data\"]\n[backup.archive]\ndestination = \"{}\"\nrecipients = [\"age1abc\"]\n[backup.schedule]\nevery = \"1h\"\nkeep = 2\n",
            root.join("backups").display()
        );
        tokio::fs::write(stack.join("aegis.toml"), policy)
            .await
            .unwrap();
    }

    async fn probing(name: &str, daemon: &FakeEngine) -> Kept {
        upkeep_probing(name, &daemon.socket().display().to_string()).await
    }

    /// The same upkeep whose drift probe asks the daemon at `socket`.
    async fn upkeep_probing(name: &str, socket: &str) -> Kept {
        let root = TempRoot::new(&format!("upkeep-{name}"));
        write_stack(&root).await;
        let repository = repository_of(&root);
        // A daemon that is there and has no such volume: the whole depth of a backup round runs.
        let volumes = FakeEngine::start(&format!("up-{name}"), no_volume);
        let docker = DockerBackup::with_program("/nonexistent/aegis-compose")
            .on_socket(volumes.socket())
            .with_image("img");
        let backups = Backups::new(docker, FsVault, SystemCalendar);
        let checkout = HostPath::new(root.join("checkout").display().to_string()).unwrap();
        let duty = Duty::new(HostName::new("box").unwrap(), backups, repository);
        let census = DockerCensus::with_socket(socket);
        let probe = Probe::new(census, FingerprintFiles::new(root.join("state")));
        let watch = Watch::new(HostName::new("box").unwrap(), repository_of(&root), probe);
        let upkeep = Upkeep::new(duty.keeping_out_of(checkout)).watching(watch);
        Kept {
            upkeep,
            scratch: vec![root],
            _volumes: volumes,
            daemon: None,
        }
    }

    /// A daemon that lists one container of `app` in `state`.
    fn fake_docker(name: &str, state: &str) -> FakeEngine {
        fake_listing(name, &[&format!("app|busybox:1|{state}|137|h1")])
    }

    /// The container a `service|image|status|exit|hash` line stands for.
    fn listed(identifier: usize, line: &str) -> serde_json::Value {
        let fields: Vec<&str> = line.split('|').collect();
        let [service, image, state, exit, hash] = <[&str; 5]>::try_from(fields).unwrap();
        let more = serde_json::json!({
            "Config": { "Image": image, "Labels": { "com.docker.compose.config-hash": hash } },
            "State": { "Status": state, "ExitCode": exit.parse::<i64>().unwrap() },
        });
        container(&format!("c{identifier}"), service, &more)
    }

    /// A daemon that runs the containers `lines` stand for.
    fn fake_listing(name: &str, lines: &[&str]) -> FakeEngine {
        let each = lines.iter().flat_map(|line| line.lines()).enumerate();
        let containers: Vec<_> = each.map(|(index, line)| listed(index, line)).collect();
        FakeEngine::running(name, containers)
    }

    /// A daemon that knows no volume.
    fn no_volume(_call: &Received) -> Reply {
        Reply::status(404, "no such volume")
    }

    const NODE: &str = "tags = [\"tag:app\"]\n[nodes.web]\nroutes = [{ service = \"app\", port = 80 }]\ncerts = [\"app\"]\n";

    /// What the drift probe finds in the vault stack with a node, when Docker lists `lines`.
    async fn drift_of_a_node_stack(name: &str, lines: &[&str]) -> Vec<ServiceDrift> {
        let docker = fake_listing(name, lines);
        let kept = probing(name, &docker).await;
        let policy = kept.scratch[0].join("checkout/hosts/box/vault/aegis.toml");
        tokio::fs::write(policy, NODE).await.unwrap();
        kept.upkeep.annotate(reported()).await;
        let pushed = kept.upkeep.look().await;
        pushed.map_or_default(|report| report.stacks()[0].drift().to_vec())
    }

    async fn finds_only_the_stray_beside_the_sidecars() {
        let found = drift_of_a_node_stack(
            "sidecars",
            &[
                "app|busybox:1|running|0|h1",
                "tailscale-web|tailscale/tailscale:v1.104.7|running|0|h2",
                "caddy-web|caddy:2.11.9|running|0|h3",
                "certs-web|tailscale/tailscale:v1.104.7|running|0|h4",
                "debug|busybox:1|running|0|h5",
            ],
        )
        .await;
        assert_eq!(found, [ServiceDrift::new("debug", ServiceDriftKind::Extra)]);
    }

    async fn finds_a_sidecar_on_another_image() {
        let found = drift_of_a_node_stack(
            "sidecar-image",
            &[
                "app|busybox:1|running|0|h1",
                "tailscale-web|tailscale/tailscale:v1.104.7|running|0|h2",
                "caddy-web|caddy:2.0.0|running|0|h3",
                "certs-web|tailscale/tailscale:v1.104.7|running|0|h4",
            ],
        )
        .await;
        assert_eq!(
            found,
            [ServiceDrift::new("caddy-web", ServiceDriftKind::Changed)]
        );
    }

    #[test]
    fn the_services_aegis_adds_for_a_node_are_not_extra_but_a_stray_container_is() {
        runtime().block_on(finds_only_the_stray_beside_the_sidecars());
    }

    #[test]
    fn a_sidecar_on_another_image_than_the_override_names_is_changed() {
        runtime().block_on(finds_a_sidecar_on_another_image());
    }

    fn reported() -> StatusReport {
        let stack = StackStatus::new("hosts/box/vault", StackState::Running, Vec::new());
        StatusReport::new("box", "abc1234", vec![stack])
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    async fn pushes_the_failure() {
        let kept = upkeep("pushed").await;
        assert!(
            kept.upkeep.annotate(reported()).await.stacks()[0]
                .backup()
                .is_none()
        );
        let pushed = kept.upkeep.tend().await.unwrap();
        let backup = pushed.stacks()[0].backup().unwrap();
        assert!(backup.failure().is_some());
        assert_eq!(backup.last_success(), None);
    }

    async fn carries_the_last_round() {
        let kept = upkeep("carried").await;
        assert!(kept.upkeep.tend().await.is_none());
        let shown = kept.upkeep.annotate(reported()).await;
        assert!(shown.stacks()[0].backup().unwrap().failure().is_some());
    }

    async fn stays_quiet() {
        let kept = upkeep("quiet").await;
        kept.upkeep.annotate(reported()).await;
        assert!(kept.upkeep.tend().await.is_some());
        assert!(kept.upkeep.tend().await.is_none());
    }

    async fn probed_upkeep(name: &str, state: &str) -> Kept {
        let docker = fake_docker(name, state);
        let mut kept = probing(name, &docker).await;
        kept.upkeep.annotate(reported()).await;
        kept.daemon = Some(docker);
        kept
    }

    async fn pushes_a_stopped_container() {
        let kept = probed_upkeep("stopped", "exited").await;
        let pushed = kept.upkeep.look().await.unwrap();
        assert_eq!(pushed.stacks()[0].drift(), stopped());
    }

    async fn pushes_it_once() {
        let kept = probed_upkeep("once", "exited").await;
        kept.upkeep.look().await.unwrap();
        assert!(kept.upkeep.look().await.is_none());
    }

    async fn carries_it_into_the_next_reconcile_report() {
        let kept = probed_upkeep("carried-drift", "exited").await;
        kept.upkeep.look().await.unwrap();
        let later = kept.upkeep.annotate(reported()).await;
        assert_eq!(later.stacks()[0].drift(), stopped());
    }

    fn stopped() -> Vec<ServiceDrift> {
        vec![ServiceDrift::new("app", ServiceDriftKind::Stopped)]
    }

    async fn finds_nothing_in_a_running_container() {
        let kept = probed_upkeep("running", "running").await;
        assert!(kept.upkeep.look().await.is_none());
    }

    #[test]
    fn a_stack_stopped_outside_aegis_is_pushed_as_drift() {
        runtime().block_on(pushes_a_stopped_container());
    }

    #[test]
    fn the_same_drift_is_pushed_once() {
        runtime().block_on(pushes_it_once());
    }

    #[test]
    fn a_later_reconcile_report_keeps_the_drift_found_between_reconciles() {
        runtime().block_on(carries_it_into_the_next_reconcile_report());
    }

    #[test]
    fn a_running_stack_is_not_pushed() {
        runtime().block_on(finds_nothing_in_a_running_container());
    }

    #[test]
    fn a_failed_backup_reaches_the_report_pushed_after_the_round() {
        runtime().block_on(pushes_the_failure());
    }

    #[test]
    fn a_later_reconcile_report_carries_the_standing_of_the_last_round() {
        runtime().block_on(carries_the_last_round());
    }

    #[test]
    fn nothing_is_pushed_when_the_standing_did_not_change() {
        runtime().block_on(stays_quiet());
    }
}
