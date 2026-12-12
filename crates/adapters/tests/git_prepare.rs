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
impl Process for DiesInInit {
    async fn run(&self, request: &ProcessRequest) -> Result<ProcessOutput, Reason> {
        let words = request.argument_list().as_slice();
        let initialising = words.iter().any(|word| word.as_str() == "init");
        if initialising && !self.died.swap(true, Ordering::SeqCst) {
            let directory = words.get(1).map(|word| word.as_str().to_owned());
            let partial = std::path::Path::new(directory.as_deref().unwrap_or("")).join(".git");
            tokio::fs::create_dir_all(partial).await.ok();
            return Err(Reason::new(&"git was killed"));
        }
        TokioProcess.run(request).await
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
async fn origin(root: &std::path::Path) -> Remote {
    let origin = root.join("origin");
    tokio::fs::create_dir_all(&origin).await.unwrap();
    let init = Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .arg(&origin)
        .status()
        .await
        .unwrap();
    assert!(init.success());
    let commit = Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["-C"])
        .arg(&origin)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "one",
        ])
        .status()
        .await
        .unwrap();
    assert!(commit.success());
    Remote::new(origin.to_str().unwrap(), "main").unwrap()
}

#[cfg(test)]
fn scratch(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("aegis-prepare-{}-{name}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(&root).unwrap();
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
        let root = scratch("half-made");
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
        let root = scratch("marked");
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
        let root = scratch("foreign");
        let work = root.join("work");
        tokio::fs::create_dir_all(work.join(".git")).await.unwrap();
        let follower = follower(&work, origin(&root).await);
        assert!(follower.advance().await.is_err());
        assert!(follower.advance().await.is_err());
        assert!(!work.join(".git/aegis-managed").exists());
    });
}
