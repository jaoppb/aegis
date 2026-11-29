//! The daemon images must be able to run `ssh`: OpenSSH looks up its own uid in the user
//! database before anything else, so an image without `/etc/passwd` cannot fetch a private
//! repository over ssh. It is ignored because it builds and loads the images (nix and docker);
//! `just images-ssh-check` runs it, and CI runs it after `just build-release`, which makes the
//! builds here cache hits. It lives here because this crate's tests already shell out to `docker`.

use std::process::{Command, Stdio};

const IMAGES: [&str; 2] = ["aegis-controller-image", "aegis-agent-image"];

#[test]
#[ignore = "builds and loads the images: run it with `just images-ssh-check`"]
fn ssh_runs_inside_every_daemon_image() {
    let failures: Vec<String> = IMAGES
        .iter()
        .filter_map(|package| ssh_in(package).err().map(|why| format!("{package}: {why}")))
        .collect();
    assert!(
        failures.is_empty(),
        "ssh fails in:\n{}",
        failures.join("\n")
    );
}

fn ssh_in(package: &str) -> Result<(), String> {
    let reference = load(package)?;
    let output = Command::new("docker")
        .args(["run", "--rm", "--network", "none", "--entrypoint", "ssh"])
        .args([reference.as_str(), "-G", "github.com"])
        .output()
        .map_err(|error| format!("cannot run `docker`: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
}

/// Builds the image, streams it into the Docker daemon and returns its `name:tag`.
fn load(package: &str) -> Result<String, String> {
    let built = run(Command::new("nix")
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .args([
            "build",
            &format!(".#{package}"),
            "--no-link",
            "--print-out-paths",
        ]))?;
    let mut stream = Command::new(built.trim())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot stream the image: {error}"))?;
    let pipe = stream.stdout.take().ok_or("no image stream")?;
    let loaded = run(Command::new("docker").arg("load").stdin(pipe));
    let streamed = stream.wait().map_err(|error| error.to_string())?;
    let loaded = loaded?;
    if !streamed.success() {
        return Err(format!("the image stream failed: {streamed}"));
    }
    let (_, reference) = loaded
        .trim()
        .rsplit_once("Loaded image: ")
        .ok_or_else(|| format!("unexpected `docker load` output: {loaded}"))?;
    Ok(reference.to_owned())
}

fn run(command: &mut Command) -> Result<String, String> {
    let output = command
        .output()
        .map_err(|error| format!("cannot run {command:?}: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
