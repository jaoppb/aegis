//! A container that does one job and is removed: created with no network, started, waited for and
//! removed on every outcome.

use std::sync::OnceLock;
use std::time::Duration;

use aegis_application::Clock;
use bollard::models::{ContainerCreateBody, HostConfig};
use bollard::query_parameters::{
    CreateContainerOptionsBuilder, CreateImageOptionsBuilder, LogsOptionsBuilder,
    RemoveContainerOptionsBuilder,
};
use futures_util::{StreamExt, TryStreamExt};

use super::{Engine, Fault};

/// How long removing a finished or abandoned container may take.
const REMOVE_LIMIT: Duration = Duration::from_mins(2);

/// What to run: the image, the command and the mounts.
#[derive(Debug, Clone)]
pub(crate) struct Throwaway {
    body: ContainerCreateBody,
    reads_stderr: bool,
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
            reads_stderr: false,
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
    pub(crate) fn reading_stderr(mut self) -> Self {
        self.reads_stderr = true;
        self
    }

    fn image(&self) -> &str {
        self.body.image.as_deref().unwrap_or_default()
    }
}

/// How a throw-away container ended.
#[derive(Debug, Clone)]
pub(crate) struct Finished {
    code: i64,
    stderr: String,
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
        let done = self.bounded(limit, self.attempt(job, &made, limit)).await;
        if let Some(identifier) = made.get() {
            self.remove(identifier).await.ok();
        }
        done?
    }

    async fn attempt(
        &self,
        job: &Throwaway,
        made: &OnceLock<String>,
        limit: Duration,
    ) -> Result<Finished, Fault> {
        let identifier = self.create(job, limit).await?;
        let identifier = made.get_or_init(|| identifier);
        self.start(identifier, limit).await?;
        let code = self.wait(identifier, limit).await?;
        let wanted = code != 0 && job.reads_stderr;
        let stderr = if wanted {
            self.stderr_of(identifier, limit).await?
        } else {
            String::new()
        };
        Ok(Finished { code, stderr })
    }

    /// The identifier of a new container for `job`, pulling its image first when it is missing.
    async fn create(&self, job: &Throwaway, limit: Duration) -> Result<String, Fault> {
        match self.create_once(job, limit).await {
            Err(fault) if fault.is_missing() => {
                self.pull(job.image(), limit).await?;
                self.create_once(job, limit).await
            }
            made => made,
        }
    }

    async fn create_once(&self, job: &Throwaway, limit: Duration) -> Result<String, Fault> {
        let body = job.body.clone();
        let made = self.ask(limit, |docker| async move {
            docker.create_container(None, body).await
        });
        Ok(made.await?.id)
    }

    /// Pull `image` with no credentials.
    async fn pull(&self, image: &str, limit: Duration) -> Result<(), Fault> {
        let options = CreateImageOptionsBuilder::new().from_image(image);
        let options = match tag_of(image) {
            Some(tag) => options.tag(tag),
            None => options,
        };
        let options = options.build();
        self.ask(limit, |docker| {
            docker
                .create_image(Some(options), None, None)
                .try_for_each(|_| std::future::ready(Ok(())))
        })
        .await
    }

    /// Create the container `name` from `body` and start it, removing it when it cannot start.
    pub(crate) async fn launch(
        &self,
        name: &str,
        body: ContainerCreateBody,
        limit: Duration,
    ) -> Result<(), Fault> {
        let options = CreateContainerOptionsBuilder::new().name(name).build();
        let made = self.ask(limit, |docker| async move {
            docker.create_container(Some(options), body).await
        });
        let identifier = made.await?.id;
        let started = self.start(&identifier, limit).await;
        if started.is_err() {
            self.remove(&identifier).await.ok();
        }
        started
    }

    /// Start the container `identifier`.
    async fn start(&self, identifier: &str, limit: Duration) -> Result<(), Fault> {
        let identifier = identifier.to_owned();
        self.ask(limit, |docker| async move {
            docker.start_container(&identifier, None).await.map(drop)
        })
        .await
    }

    async fn wait(&self, identifier: &str, limit: Duration) -> Result<i64, Fault> {
        let identifier = identifier.to_owned();
        let waited = self.ask(limit, |docker| async move {
            let mut answers = std::pin::pin!(docker.wait_container(&identifier, None));
            match answers.next().await {
                Some(Ok(answer)) => Ok(Some(answer.status_code)),
                Some(Err(bollard::errors::Error::DockerContainerWaitError { code, .. })) => {
                    Ok(Some(code))
                }
                Some(Err(error)) => Err(error),
                None => Ok(None),
            }
        });
        waited.await?.ok_or(Fault::Failed)
    }

    async fn stderr_of(&self, identifier: &str, limit: Duration) -> Result<String, Fault> {
        let identifier = identifier.to_owned();
        let options = LogsOptionsBuilder::new().stderr(true).build();
        let frames = self.ask(limit, |docker| {
            docker
                .logs(&identifier, Some(options))
                .try_collect::<Vec<_>>()
        });
        let frames = frames.await?;
        let bytes: Vec<u8> = frames
            .iter()
            .flat_map(|frame| frame.as_ref().to_vec())
            .collect();
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Remove the container `identifier`, running or not.
    async fn remove(&self, identifier: &str) -> Result<(), Fault> {
        let identifier = identifier.to_owned();
        let options = RemoveContainerOptionsBuilder::new().force(true).build();
        self.ask(REMOVE_LIMIT, |docker| async move {
            docker.remove_container(&identifier, Some(options)).await
        })
        .await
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
