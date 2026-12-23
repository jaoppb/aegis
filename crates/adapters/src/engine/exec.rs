//! A command run in a running container, with no terminal and no standard input.

use std::time::Duration;

use aegis_application::Clock;
use bollard::exec::{StartExecOptions, StartExecResults};
use bollard::models::ExecConfig;
use futures_util::TryStreamExt;

use super::{Engine, Fault};

/// How long to wait between two looks at a command whose output ended.
const POLL: Duration = Duration::from_millis(100);

/// The words to run in the container `container`.
#[derive(Debug, Clone)]
pub(crate) struct Exec {
    container: String,
    words: Vec<String>,
}

impl Exec {
    /// Run `words` in `container`.
    pub(crate) const fn new(container: String, words: Vec<String>) -> Self {
        Self { container, words }
    }

    fn config(&self) -> ExecConfig {
        ExecConfig {
            cmd: Some(self.words.clone()),
            attach_stdout: Some(true),
            attach_stderr: Some(true),
            ..ExecConfig::default()
        }
    }
}

impl<Time: Clock + Sync> Engine<Time> {
    /// Run `exec` within `limit` and give its exit code.
    pub(crate) async fn execute(&self, exec: &Exec, limit: Duration) -> Result<i64, Fault> {
        self.bounded(limit, self.follow(exec, limit)).await?
    }

    async fn follow(&self, exec: &Exec, limit: Duration) -> Result<i64, Fault> {
        let identifier = self.prepare(exec, limit).await?;
        self.drain(&identifier, limit).await?;
        self.exit_of(&identifier, limit).await
    }

    async fn prepare(&self, exec: &Exec, limit: Duration) -> Result<String, Fault> {
        let container = exec.container.clone();
        let config = exec.config();
        let made = self.ask(limit, |docker| async move {
            docker.create_exec(&container, config).await
        });
        Ok(made.await?.id)
    }

    /// Start the command and read its output to the end, keeping none of it.
    async fn drain(&self, identifier: &str, limit: Duration) -> Result<(), Fault> {
        let identifier = identifier.to_owned();
        let options = StartExecOptions {
            detach: false,
            tty: false,
            output_capacity: None,
        };
        self.ask(limit, |docker| async move {
            match docker.start_exec(&identifier, Some(options)).await? {
                StartExecResults::Attached { output, .. } => {
                    output.try_for_each(|_| std::future::ready(Ok(()))).await
                }
                StartExecResults::Detached => Ok(()),
            }
        })
        .await
    }

    async fn exit_of(&self, identifier: &str, limit: Duration) -> Result<i64, Fault> {
        loop {
            if let Some(code) = self.ended(identifier, limit).await? {
                return Ok(code);
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// The exit code of the command, or `None` while it still runs.
    async fn ended(&self, identifier: &str, limit: Duration) -> Result<Option<i64>, Fault> {
        let identifier = identifier.to_owned();
        let looked = self.ask(limit, |docker| async move {
            docker.inspect_exec(&identifier).await
        });
        let looked = looked.await?;
        let running = looked.running.unwrap_or_default();
        Ok(looked.exit_code.filter(|_| !running))
    }
}
