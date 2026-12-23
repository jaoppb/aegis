//! A command run in a running container, with no terminal and no standard input.

use std::time::Duration;

use aegis_application::Clock;
use bollard::Docker;
use bollard::errors::Error;
use bollard::exec::{StartExecOptions, StartExecResults};
use bollard::models::ExecConfig;
use futures_util::TryStreamExt;

use super::{Engine, Exec, Fault};

/// How long to wait between two looks at a command whose output ended.
const POLL: Duration = Duration::from_millis(100);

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

/// Start the exec `identifier` with no terminal and read what it writes until it ends.
async fn run_to_the_end(docker: &Docker, identifier: &str) -> Result<(), Error> {
    let options = StartExecOptions {
        detach: false,
        tty: false,
        output_capacity: None,
    };
    let started = docker.start_exec(identifier, Some(options)).await?;
    let StartExecResults::Attached { output, .. } = started else {
        return Ok(());
    };
    output.try_for_each(|_| std::future::ready(Ok(()))).await
}

/// The exit code of the exec `identifier`, looked for until it has ended.
async fn exit_of<Time: Clock + Sync>(
    engine: &Engine<Time>,
    identifier: &str,
    limit: Duration,
) -> Result<i64, Fault> {
    let mut ended = engine.ended(identifier, limit).await?;
    while ended.is_none() {
        tokio::time::sleep(POLL).await;
        ended = engine.ended(identifier, limit).await?;
    }
    ended.ok_or(Fault::Failed)
}

impl<Time: Clock + Sync> Engine<Time> {
    /// Run `exec` within `limit` and give its exit code.
    pub(crate) async fn execute(&self, exec: &Exec, limit: Duration) -> Result<i64, Fault> {
        self.bounded(limit, self.follow(exec, limit)).await?
    }

    async fn follow(&self, exec: &Exec, limit: Duration) -> Result<i64, Fault> {
        let identifier = self.prepare(exec, limit).await?;
        self.drain(&identifier, limit).await?;
        exit_of(self, &identifier, limit).await
    }

    async fn prepare(&self, exec: &Exec, limit: Duration) -> Result<String, Fault> {
        let docker = self.client().await?;
        let made = docker.create_exec(&exec.container, exec.config());
        Ok(self.answer(limit, made).await?.id)
    }

    /// Start the command and read its output to the end, keeping none of it.
    async fn drain(&self, identifier: &str, limit: Duration) -> Result<(), Fault> {
        let docker = self.client().await?;
        self.answer(limit, run_to_the_end(&docker, identifier))
            .await
    }

    /// The exit code of the command, or `None` while it still runs.
    async fn ended(&self, identifier: &str, limit: Duration) -> Result<Option<i64>, Fault> {
        let docker = self.client().await?;
        let looked = docker.inspect_exec(identifier);
        let looked = self.answer(limit, looked).await?;
        let running = looked.running.unwrap_or_default();
        Ok(looked.exit_code.filter(|_| !running))
    }
}
