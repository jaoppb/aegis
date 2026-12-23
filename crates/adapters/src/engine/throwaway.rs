//! A container that does one job and is removed: created with no network, started, waited for and
//! removed on every outcome.

use std::sync::OnceLock;
use std::time::Duration;

use aegis_application::Clock;
use bollard::Docker;
use bollard::errors::Error;
use bollard::models::{ContainerCreateBody, HostConfig};
use bollard::query_parameters::{
    CreateContainerOptionsBuilder, CreateImageOptionsBuilder, LogsOptionsBuilder,
    RemoveContainerOptionsBuilder,
};
use futures_util::{StreamExt, TryStreamExt};

use super::{Engine, Errors, Fault, Finished, Named, Throwaway, Timed};

/// How long removing a finished or abandoned container may take.
const REMOVE_LIMIT: Duration = Duration::from_mins(2);

impl Named {
    /// The container `name` made from `body`.
    pub(crate) const fn new(name: String, body: ContainerCreateBody) -> Self {
        Self { name, body }
    }
}

impl Throwaway {
    /// A container of `image` with no network, running `entrypoint`.
    pub(crate) fn new(image: &str, entrypoint: &str) -> Self {
        let host = HostConfig {
            network_mode: Some("none".to_owned()),
            ..HostConfig::default()
        };
        let body = ContainerCreateBody {
            image: Some(image.to_owned()),
            entrypoint: Some(vec![entrypoint.to_owned()]),
            host_config: Some(host),
            ..ContainerCreateBody::default()
        };
        Self {
            body,
            errors: Errors::Ignored,
        }
    }

    /// The same, with `words` added to its arguments.
    pub(crate) fn arguments<Words>(mut self, words: Words) -> Self
    where
        Words: IntoIterator,
        Words::Item: Into<String>,
    {
        let command = self.body.cmd.get_or_insert_default();
        command.extend(words.into_iter().map(Into::into));
        self
    }

    /// The same, with `bind` (`source:target[:ro]`) mounted.
    pub(crate) fn binding<Bind: Into<String>>(mut self, bind: Bind) -> Self {
        let host = self.body.host_config.get_or_insert_default();
        host.binds.get_or_insert_default().push(bind.into());
        self
    }

    /// The same, keeping what a failed command wrote on its standard error.
    pub(crate) const fn reading_stderr(mut self) -> Self {
        self.errors = Errors::Read;
        self
    }

    fn image(&self) -> &str {
        self.body.image.as_deref().unwrap_or_default()
    }
}

impl Finished {
    /// The exit code of its command.
    pub(crate) const fn code(&self) -> i64 {
        self.code
    }

    /// What it wrote on standard error, when it failed and the job asked for it.
    pub(crate) fn stderr(&self) -> &str {
        &self.stderr
    }
}

/// The tag to pull for `image`: a reference with no tag or digest would pull every tag.
fn tag_of(image: &str) -> Option<&'static str> {
    let name = image.rsplit('/').next().unwrap_or(image);
    (!name.contains([':', '@'])).then_some("latest")
}

impl<Time: Clock + Sync> Engine<Time> {
    /// Run `job` to its end, within `limit`, and remove its container however it ends.
    pub(crate) async fn run(&self, job: &Throwaway, limit: Duration) -> Result<Finished, Fault> {
        let made = OnceLock::new();
        let done = self
            .bounded(limit, self.attempt(Timed { job, limit }, &made))
            .await;
        remove_made(self, made.get()).await;
        done?
    }

    async fn attempt(&self, run: Timed<'_>, made: &OnceLock<String>) -> Result<Finished, Fault> {
        let Timed { job, limit } = run;
        let identifier = create_or_pull(self, job, limit).await?;
        let identifier = made.get_or_init(|| identifier);
        self.start(identifier, limit).await?;
        let code = self.wait(identifier, limit).await?;
        let wanted = (code != 0 && job.errors == Errors::Read).then_some(limit);
        let stderr = kept_stderr(self, identifier, wanted).await?;
        Ok(Finished { code, stderr })
    }

    async fn create_once(&self, job: &Throwaway, limit: Duration) -> Result<String, Fault> {
        let docker = self.client().await?;
        let made = docker.create_container(None, job.body.clone());
        Ok(self.answer(limit, made).await?.id)
    }

    /// Pull `image` with no credentials.
    async fn pull(&self, image: &str, limit: Duration) -> Result<(), Fault> {
        let options = CreateImageOptionsBuilder::new().from_image(image);
        let options = match tag_of(image) {
            Some(tag) => options.tag(tag),
            None => options,
        };
        let docker = self.client().await?;
        let pulled = docker.create_image(Some(options.build()), None, None);
        let pulled = pulled.try_for_each(|_| std::future::ready(Ok(())));
        self.answer(limit, pulled).await
    }

    /// Create the container `named` and start it, removing it when it cannot start.
    pub(crate) async fn launch(&self, named: Named, limit: Duration) -> Result<(), Fault> {
        let options = CreateContainerOptionsBuilder::new()
            .name(&named.name)
            .build();
        let docker = self.client().await?;
        let made = docker.create_container(Some(options), named.body);
        let identifier = self.answer(limit, made).await?.id;
        let started = self.start(&identifier, limit).await;
        remove_unstarted(self, &identifier, started).await
    }

    /// Start the container `identifier`.
    async fn start(&self, identifier: &str, limit: Duration) -> Result<(), Fault> {
        let docker = self.client().await?;
        let started = docker.start_container(identifier, None);
        self.answer(limit, started).await.map(drop)
    }

    async fn wait(&self, identifier: &str, limit: Duration) -> Result<i64, Fault> {
        let docker = self.client().await?;
        let waited = self.answer(limit, first_exit(&docker, identifier));
        waited.await?.ok_or(Fault::Failed)
    }

    async fn stderr_of(&self, identifier: &str, limit: Duration) -> Result<String, Fault> {
        let options = LogsOptionsBuilder::new().stderr(true).build();
        let docker = self.client().await?;
        let frames = docker
            .logs(identifier, Some(options))
            .try_collect::<Vec<_>>();
        let frames = self.answer(limit, frames).await?;
        let bytes: Vec<u8> = frames
            .iter()
            .flat_map(|frame| frame.as_ref().to_vec())
            .collect();
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Remove the container `identifier`, running or not.
    async fn remove(&self, identifier: &str) -> Result<(), Fault> {
        let options = RemoveContainerOptionsBuilder::new().force(true).build();
        let docker = self.client().await?;
        let removed = docker.remove_container(identifier, Some(options));
        self.answer(REMOVE_LIMIT, removed).await
    }
}

/// Remove the container that was made, when one was.
async fn remove_made<Time: Clock + Sync>(engine: &Engine<Time>, made: Option<&String>) {
    if let Some(identifier) = made {
        engine.remove(identifier).await.ok();
    }
}

/// The identifier of a new container for `job`, pulling its image first when it is missing.
async fn create_or_pull<Time: Clock + Sync>(
    engine: &Engine<Time>,
    job: &Throwaway,
    limit: Duration,
) -> Result<String, Fault> {
    match engine.create_once(job, limit).await {
        Err(fault) if fault.is_missing() => {
            engine.pull(job.image(), limit).await?;
            engine.create_once(job, limit).await
        }
        made => made,
    }
}

/// What the container wrote on standard error, read only when `wanted` gives a limit.
async fn kept_stderr<Time: Clock + Sync>(
    engine: &Engine<Time>,
    identifier: &str,
    wanted: Option<Duration>,
) -> Result<String, Fault> {
    let Some(limit) = wanted else {
        return Ok(String::new());
    };
    engine.stderr_of(identifier, limit).await
}

/// `started`, after removing the container that could not start.
async fn remove_unstarted<Time: Clock + Sync>(
    engine: &Engine<Time>,
    identifier: &str,
    started: Result<(), Fault>,
) -> Result<(), Fault> {
    if started.is_err() {
        engine.remove(identifier).await.ok();
    }
    started
}

/// The exit code the daemon answers the wait for `identifier` with, if it answers one.
async fn first_exit(docker: &Docker, identifier: &str) -> Result<Option<i64>, Error> {
    let mut answers = std::pin::pin!(docker.wait_container(identifier, None));
    match answers.next().await {
        Some(Ok(answer)) => Ok(Some(answer.status_code)),
        Some(Err(Error::DockerContainerWaitError { code, .. })) => Ok(Some(code)),
        Some(Err(error)) => Err(error),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_untagged_image_is_pulled_as_latest_and_others_as_written() {
        assert_eq!(tag_of("host:5000/team/app"), Some("latest"));
        assert_eq!(tag_of("busybox:1"), None);
        assert_eq!(tag_of("app@sha256:abc"), None);
    }
}
