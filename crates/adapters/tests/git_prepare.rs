//! A work directory a failed `git init` left half-made, with the real git otherwise.

use std::sync::atomic::{AtomicBool, Ordering};

use aegis_adapters::{GitFollower, Remote, TokioClock, TokioProcess};
use aegis_application::{Executor, Process, ProcessOutput, ProcessRequest, Reason, Upstream};
use tokio::process::Command;

/// The real git, except that its first `init` makes a bare `.git` and then dies.
#[cfg(test)]
struct DiesInInit {
    died: AtomicBool,
}

#[cfg(test)]
impl DiesInInit {
    fn dies_now(&self, request: &ProcessRequest) -> bool {
        let words = request.argument_list().as_slice();
        let initialising = words.iter().any(|word| word.as_str() == "init");
        initialising && !self.died.swap(true, Ordering::SeqCst)
    }
}

#[cfg(test)]
async fn leave_partial_git_directory(request: &ProcessRequest) {
    let words = request.argument_list().as_slice();
    let directory = words.get(1).map_or("", |word| word.as_str());
    let partial = std::path::Path::new(directory).join(".git");
    tokio::fs::create_dir_all(partial).await.ok();
}

#[cfg(test)]
async fn die(request: &ProcessRequest) -> Result<ProcessOutput, Reason> {
    leave_partial_git_directory(request).await;
    Err(Reason::new(&"git was killed"))
}

#[cfg(test)]
async fn behave(failing: &DiesInInit, request: &ProcessRequest) -> Result<ProcessOutput, Reason> {
    if !failing.dies_now(request) {
        return TokioProcess.run(request).await;
    }
    die(request).await
}

#[cfg(test)]
impl Process for DiesInInit {
    async fn run(&self, request: &ProcessRequest) -> Result<ProcessOutput, Reason> {
        behave(self, request).await
    }
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
async fn git(arguments: &[&std::ffi::OsStr]) {
    let status = Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(arguments)
        .status()
        .await
        .unwrap();
    assert!(status.success());
}

#[cfg(test)]
async fn origin(root: &std::path::Path) -> Remote {
    let origin = root.join("origin");
    tokio::fs::create_dir_all(&origin).await.unwrap();
    let path = origin.as_os_str();
    git(&[
        "init".as_ref(),
        "-q".as_ref(),
        "-b".as_ref(),
        "main".as_ref(),
        path,
    ])
    .await;
    let commit = ["-C".as_ref(), path, "commit".as_ref(), "-q".as_ref()];
    git(&[
        commit[0],
        commit[1],
        commit[2],
        commit[3],
        "--allow-empty".as_ref(),
        "-m".as_ref(),
        "one".as_ref(),
    ])
    .await;
    Remote::new(origin.to_str().unwrap(), "main").unwrap()
}

#[cfg(test)]
async fn scratch(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("aegis-prepare-{}-{name}", std::process::id()));
    tokio::fs::remove_dir_all(&root).await.ok();
    tokio::fs::create_dir_all(&root).await.unwrap();
    root
}

#[cfg(test)]
fn follower(directory: &std::path::Path, remote: Remote) -> impl Upstream {
    let process = DiesInInit {
        died: AtomicBool::new(false),
    };
    GitFollower::with_runner(directory, remote, Executor::new(process, TokioClock))
}

#[test]
fn a_work_directory_a_failed_init_left_half_made_is_rebuilt_on_the_next_look() {
    block_on(async {
        let root = scratch("half-made").await;
        let work = root.join("work");
        let follower = follower(&work, origin(&root).await);
        assert!(follower.advance().await.is_err());
        assert!(follower.advance().await.is_ok());
        assert!(work.join(".git/aegis-managed").exists());
    });
}

#[test]
fn an_init_into_a_git_directory_that_holds_the_marker_keeps_the_marker() {
    block_on(async {
        let root = scratch("marked").await;
        let work = root.join("work");
        tokio::fs::create_dir_all(work.join(".git")).await.unwrap();
        tokio::fs::write(work.join(".git/aegis-managed"), "")
            .await
            .unwrap();
        let follower = follower(&work, origin(&root).await);
        assert!(follower.advance().await.is_err());
        assert!(follower.advance().await.is_ok());
        assert!(work.join(".git/aegis-managed").exists());
    });
}

#[test]
fn a_git_directory_aegis_never_marked_is_refused_even_after_a_failed_init() {
    block_on(async {
        let root = scratch("foreign").await;
        let work = root.join("work");
        tokio::fs::create_dir_all(work.join(".git")).await.unwrap();
        let follower = follower(&work, origin(&root).await);
        assert!(follower.advance().await.is_err());
        assert!(follower.advance().await.is_err());
        assert!(!work.join(".git/aegis-managed").exists());
    });
}
