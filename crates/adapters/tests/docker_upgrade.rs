//! The upgrade against a real Docker daemon: a good image is kept and a deliberately broken one is
//! rolled back. Run with `just docker-test`; the tests are ignored in the ordinary run because they
//! need a daemon and a local image.

use std::path::Path;
use std::process::Stdio;

use aegis_adapters::{DockerCompose, DockerContainers, TokioClock};
use aegis_application::{BuiltServices, DeployRequest, Target, Upgrade, Upgraded};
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
        let project = ProjectName::of(&StackName::new(format!("e2e-{suffix}")).unwrap()).unwrap();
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

#[cfg(test)]
fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}
