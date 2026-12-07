//! The publisher against a real local repository: it commits a change on top of a base commit,
//! pushes a branch of its own and leaves a branch that already holds the files alone.

use std::path::{Path, PathBuf};

use aegis_adapters::{FsRepo, GitPublisher, Remote, SerdeStackParser};
use aegis_application::{
    BranchName, Change, CommitMessage, Publisher, Replacement, load_desired_state,
};
use aegis_domain::{CommitSha, ComposeSource, RepoPath};
use tokio::process::Command;

#[cfg(test)]
fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
async fn git(directory: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_DIR")
        .args(["-c", "commit.gpgsign=false", "-c", "user.name=t", "-c"])
        .arg("user.email=t@example.com")
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "git {arguments:?} failed");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A work tree with one commit that holds the stack, pushed to `origin` as `main`; the commit.
#[cfg(test)]
async fn seed(work: &Path, origin: &str) -> String {
    git(work, &["init", "-q", "-b", "main"]).await;
    let stack = work.join("hosts/alpha/web");
    tokio::fs::create_dir_all(&stack).await.unwrap();
    let compose = "services:\n  db:\n    image: postgres:16\n";
    tokio::fs::write(stack.join("compose.yaml"), compose)
        .await
        .unwrap();
    git(work, &["add", "."]).await;
    git(work, &["commit", "-q", "-m", "one"]).await;
    git(work, &["push", "-q", origin, "main"]).await;
    git(work, &["rev-parse", "HEAD"]).await
}

#[cfg(test)]
struct Fixture {
    root: PathBuf,
    origin: PathBuf,
    base: String,
}

#[cfg(test)]
impl Fixture {
    async fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("aegis-pub-{}-{name}", std::process::id()));
        tokio::fs::remove_dir_all(&root).await.ok();
        let origin = root.join("origin.git");
        let work = root.join("work");
        tokio::fs::create_dir_all(&work).await.unwrap();
        let location = origin.to_str().unwrap();
        git(&root, &["init", "-q", "--bare", "-b", "main", location]).await;
        let head = seed(&work, location).await;
        Self {
            root,
            origin,
            base: head,
        }
    }

    fn publisher(&self) -> GitPublisher {
        let url = format!("file://{}", self.origin.display());
        let remote = Remote::new(&url, "main").unwrap();
        GitPublisher::new(self.root.join("scratch"), remote)
    }

    fn change(&self, image: &str, branch: &str) -> Change {
        let text = format!("services:\n  db:\n    image: {image}\n");
        let path = RepoPath::new("hosts/alpha/web/compose.yaml").unwrap();
        Change::new(
            CommitSha::new(&self.base).unwrap(),
            BranchName::new(branch),
            Replacement::new(path, ComposeSource::new(text)),
        )
        .with_message(CommitMessage::new("Bump images of web on alpha\n\n- db\n"))
    }

    async fn head_of(&self, branch: &str) -> String {
        git(
            &self.origin,
            &["rev-parse", &format!("refs/heads/{branch}")],
        )
        .await
    }
}

#[test]
fn a_change_becomes_one_commit_on_a_branch_of_its_own_on_top_of_the_base() {
    block_on(async {
        let fixture = Fixture::new("commit").await;
        let branch = "aegis/bump/alpha/web";
        fixture
            .publisher()
            .publish(&fixture.change("postgres:17", branch))
            .await
            .unwrap();
        let head = fixture.head_of(branch).await;
        let parent = git(&fixture.origin, &["rev-parse", &format!("{head}^")]).await;
        assert_eq!(parent, fixture.base);
        let shown = git(
            &fixture.origin,
            &["show", &format!("{head}:hosts/alpha/web/compose.yaml")],
        )
        .await;
        assert!(shown.contains("postgres:17"));
        let subject = git(&fixture.origin, &["log", "-1", "--format=%s", &head]).await;
        assert_eq!(subject, "Bump images of web on alpha");
        let main = fixture.head_of("main").await;
        assert_eq!(main, fixture.base);
    });
}

#[test]
fn publishing_the_same_files_again_leaves_the_branch_alone_and_other_files_replace_it() {
    block_on(async {
        let fixture = Fixture::new("again").await;
        let branch = "aegis/bump/alpha/web";
        let publisher = fixture.publisher();
        publisher
            .publish(&fixture.change("postgres:17", branch))
            .await
            .unwrap();
        let first = fixture.head_of(branch).await;
        publisher
            .publish(&fixture.change("postgres:17", branch))
            .await
            .unwrap();
        assert_eq!(fixture.head_of(branch).await, first);
        publisher
            .publish(&fixture.change("postgres:18", branch))
            .await
            .unwrap();
        let second = fixture.head_of(branch).await;
        assert_ne!(second, first);
        let parent = git(&fixture.origin, &["rev-parse", &format!("{second}^")]).await;
        assert_eq!(parent, fixture.base);
    });
}

#[test]
fn a_remote_that_cannot_be_reached_is_a_git_error() {
    block_on(async {
        let fixture = Fixture::new("down").await;
        let remote = Remote::new("file:///nonexistent/aegis-origin.git", "main").unwrap();
        let publisher = GitPublisher::new(fixture.root.join("scratch"), remote);
        let result = publisher
            .publish(&fixture.change("postgres:17", "aegis/bump/a/b"))
            .await;
        assert!(result.is_err());
    });
}

#[test]
fn the_bump_branch_loads_as_a_normal_commit_with_the_new_image() {
    block_on(async {
        let fixture = Fixture::new("loads").await;
        let branch = "aegis/bump/alpha/web";
        fixture
            .publisher()
            .publish(&fixture.change("postgres:17", branch))
            .await
            .unwrap();
        let clone = fixture.root.join("deployed");
        let origin = fixture.origin.to_str().unwrap();
        git(
            &fixture.root,
            &["clone", "-q", "-b", branch, origin, clone.to_str().unwrap()],
        )
        .await;
        let loaded = load_desired_state(&FsRepo::new(&clone), &SerdeStackParser::offline());
        assert!(loaded.rejected().is_empty());
        let host = loaded.state().hosts().iter().next().unwrap();
        let stack = host.stacks().iter().next().unwrap();
        let service = stack.compose().services().iter().next().unwrap();
        assert_eq!(service.source().image().unwrap().as_str(), "postgres:17");
    });
}

#[test]
fn a_change_of_several_files_is_one_commit_that_holds_all_of_them() {
    block_on(async {
        let fixture = Fixture::new("several").await;
        let branch = "aegis/bump/images/fleet";
        let toml = Replacement::new(
            RepoPath::new("aegis/aegis.toml").unwrap(),
            ComposeSource::new("[images]\ncaddy = \"caddy:2.12.0\"\n"),
        );
        let change = fixture.change("postgres:17", branch).with_replacement(toml);
        fixture.publisher().publish(&change).await.unwrap();
        let head = fixture.head_of(branch).await;
        let compose = git(
            &fixture.origin,
            &["show", &format!("{head}:hosts/alpha/web/compose.yaml")],
        )
        .await;
        let fleet = git(
            &fixture.origin,
            &["show", &format!("{head}:aegis/aegis.toml")],
        )
        .await;
        assert!(compose.contains("postgres:17"));
        assert!(fleet.contains("caddy:2.12.0"));
        let parent = git(&fixture.origin, &["rev-parse", &format!("{head}^")]).await;
        assert_eq!(parent, fixture.base);
    });
}
