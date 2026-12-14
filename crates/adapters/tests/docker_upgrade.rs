//! The upgrade against a real Docker daemon: a good image is kept and a deliberately broken one is
//! rolled back. Run with `just docker-test`; the tests are ignored in the ordinary run because they
//! need a daemon and a local image.

use std::path::Path;
use std::process::Stdio;

use aegis_adapters::{
    DockerCompose, DockerContainers, DockerHosting, Guarded, Markers, RollingBackCompose,
    TokioClock,
};
use aegis_application::{
    BuiltServices, ComposeRunner, DeployRequest, Hosting, Target, Upgrade, Upgraded,
};
use aegis_domain::{CommitSha, ProjectName, RepoPath, StackName};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Run `docker` with `arguments` and `input` on its standard input, and say what it printed.
#[cfg(test)]
async fn docker(arguments: &[&str], input: &str) -> String {
    let mut child = Command::new("docker")
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).await.unwrap();
    drop(stdin);
    let output = child.wait_with_output().await.unwrap();
    assert!(output.status.success(), "docker {arguments:?} failed");
    String::from_utf8(output.stdout).unwrap()
}

/// Build the local image `tag` that runs `command`.
#[cfg(test)]
async fn build(tag: &str, command: &str) {
    let recipe = format!("FROM busybox:1.37\nCMD {command}\n");
    docker(&["build", "-q", "-t", tag, "-"], &recipe).await;
}

#[cfg(test)]
async fn write_stack(checkout: &Path, tag: &str) {
    let directory = checkout.join("stack");
    tokio::fs::create_dir_all(&directory).await.unwrap();
    let compose = format!("services:\n  app:\n    image: {tag}\n    restart: \"no\"\n");
    tokio::fs::write(directory.join("compose.yaml"), compose)
        .await
        .unwrap();
}

#[cfg(test)]
fn request(project: &ProjectName) -> DeployRequest {
    let target = Target::new(project.clone(), RepoPath::new("stack").unwrap());
    let commit = CommitSha::new("abcdef1").unwrap();
    DeployRequest::new(target, commit, BuiltServices::default())
}

#[cfg(test)]
async fn running_image(project: &ProjectName) -> String {
    let label = format!("label=com.docker.compose.project={project}");
    let format = "{{.Config.Image}}";
    let listed = docker(&["ps", "-a", "-q", "--filter", &label], "").await;
    docker(&["inspect", "--format", format, listed.trim()], "")
        .await
        .trim()
        .to_owned()
}

#[test]
#[ignore = "needs a Docker daemon"]
fn a_broken_image_is_rolled_back_to_the_one_that_ran_before() {
    block_on(async {
        let suffix = std::process::id();
        let good = format!("aegis-e2e-good:{suffix}");
        let bad = format!("aegis-e2e-bad:{suffix}");
        build(&good, r#"["sleep","3600"]"#).await;
        build(&bad, r#"["false"]"#).await;
        let checkout = std::env::temp_dir().join(format!("aegis-upgrade-{suffix}"));
        let project =
            ProjectName::for_stack(&StackName::new(format!("e2e-{suffix}")).unwrap()).unwrap();
        let upgrade = Upgrade::new(
            DockerCompose::new(&checkout),
            DockerContainers::new(&checkout),
            TokioClock,
        );
        write_stack(&checkout, &good).await;
        let first = upgrade.run(&request(&project)).await.unwrap();
        assert_eq!(first, Upgraded::Healthy);
        write_stack(&checkout, &bad).await;
        let second = upgrade.run(&request(&project)).await.unwrap();
        assert!(matches!(second, Upgraded::RolledBack(_)));
        assert_eq!(running_image(&project).await, good);
        docker(&["compose", "-p", project.as_str(), "down"], "").await;
    });
}

/// Start a container in the Compose `project` as `service`, running `rest` (options, image,
/// arguments), and say its full id.
#[cfg(test)]
fn run_in_project(project: &str, service: &str, rest: &[&str]) -> String {
    let name = format!("{project}-{service}-1");
    let project = format!("com.docker.compose.project={project}");
    let service = format!("com.docker.compose.service={service}");
    let mut arguments = vec!["run", "-d", "--name", &name, "--label", &project];
    arguments.extend(["--label", &service]);
    arguments.extend(rest);
    docker_now(&arguments);
    docker_now(&["inspect", "--format", "{{.Id}}", &name])
}

#[cfg(test)]
fn docker_now(arguments: &[&str]) -> String {
    let output = std::process::Command::new("docker")
        .args(arguments)
        .output()
        .unwrap();
    assert!(output.status.success(), "docker {arguments:?} failed");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A file in the shape of `/proc/self/mountinfo` that lists the `hostname` file of `container`.
#[cfg(test)]
async fn hostname_of(container: &str, project: &str) -> std::path::PathBuf {
    let mounts = format!(
        "1 2 3:4 /var/lib/docker/containers/{container}/hostname /etc/hostname rw - ext4 /dev/sda rw"
    );
    let path = std::env::temp_dir().join(format!("aegis-mountinfo-{project}"));
    tokio::fs::write(&path, mounts).await.unwrap();
    path
}

/// The agent behind a `network_mode: service:` sidecar, as the bootstrap render makes it: the
/// `hostname` file it sees is the sidecar's, and the handoff helper must still run the agent's image.
#[test]
#[ignore = "needs a Docker daemon"]
fn an_agent_behind_a_network_mode_sidecar_hands_off_with_its_own_image() {
    block_on(async {
        let suffix = std::process::id();
        let agent_image = format!("aegis-e2e-agent:{suffix}");
        let recipe = "FROM busybox:1.37\nENTRYPOINT [\"sh\", \"-c\", \"sleep 120\"]\n";
        docker(&["build", "-q", "-t", &agent_image, "-"], recipe).await;
        let project = format!("aegis-e2e-host-{suffix}");
        let tail = ["--entrypoint", "sleep", "busybox:1.37", "300"];
        let sidecar = run_in_project(&project, "tailscale", &tail);
        let link = format!("container:{sidecar}");
        let agent = run_in_project(&project, "agent", &["--network", &link, &agent_image]);
        let path = hostname_of(&sidecar, &project).await;
        let hosting = DockerHosting::new("/checkout").reading_mounts(&path);
        let stack = ProjectName::parse(&project).unwrap();
        let handed = hosting.hand_off(&request(&stack)).await;
        let helper = format!("aegis-handoff-{stack}");
        let image = docker(&["inspect", "--format", "{{.Config.Image}}", &helper], "").await;
        docker(&["rm", "-f", &helper, &sidecar, &agent], "").await;
        handed.unwrap();
        assert_eq!(image.trim(), agent_image);
    });
}

#[cfg(test)]
fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

/// The controller's stack behind the rolling-back runner and a real daemon.
#[cfg(test)]
async fn guarded_compose(
    checkout: &Path,
    project: &ProjectName,
) -> RollingBackCompose<DockerCompose, DockerContainers> {
    tokio::fs::create_dir_all(checkout.join(".git"))
        .await
        .unwrap();
    let guarded = Guarded::new(
        project.clone(),
        Markers::new(checkout.join("state"), checkout),
    );
    let containers = DockerContainers::new(checkout);
    RollingBackCompose::new(DockerCompose::new(checkout), containers, guarded)
}

/// Deploy the broken stack: it is reported as rolled back and `good` still runs.
#[cfg(test)]
async fn assert_restored(
    compose: &RollingBackCompose<DockerCompose, DockerContainers>,
    project: &ProjectName,
    good: &str,
) {
    let broken = compose.converge(&request(project)).await.unwrap_err();
    assert!(broken.to_string().contains("was rolled back"));
    assert_eq!(running_image(project).await, good);
}

/// A commit whose image exits at once is rolled back to the image that ran, and is not tried again.
#[test]
#[ignore = "needs a Docker daemon"]
fn a_controller_commit_that_breaks_at_run_time_is_restored_and_not_retried() {
    block_on(async {
        let suffix = std::process::id();
        let good = format!("aegis-e2e-controller-good:{suffix}");
        let bad = format!("aegis-e2e-controller-bad:{suffix}");
        build(&good, r#"["sleep","3600"]"#).await;
        build(&bad, r#"["false"]"#).await;
        let checkout = std::env::temp_dir().join(format!("aegis-rollback-{suffix}"));
        let project =
            ProjectName::for_stack(&StackName::new(format!("e2e-{suffix}")).unwrap()).unwrap();
        let compose = guarded_compose(&checkout, &project).await;
        write_stack(&checkout, &good).await;
        compose.converge(&request(&project)).await.unwrap();
        write_stack(&checkout, &bad).await;
        assert_restored(&compose, &project, &good).await;
        assert_restored(&compose, &project, &good).await;
        docker(&["compose", "-p", project.as_str(), "down"], "").await;
    });
}
