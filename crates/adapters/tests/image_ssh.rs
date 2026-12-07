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

#[test]
#[ignore = "builds and loads the images: run it with `just images-ssh-check`"]
fn ssh_runs_as_the_host_user_bootstrap_names_in_a_mounted_passwd() {
    let passwd = std::env::temp_dir().join(format!("aegis-passwd-{}", std::process::id()));
    let line = "root:x:0:0:root:/var/lib/aegis/home:/sbin/nologin\n\
                aegis:x:964:964:aegis:/var/lib/aegis/home:/sbin/nologin\n";
    block_on(tokio::fs::write(&passwd, line)).expect("a scratch passwd");
    let mount = format!("{}:/etc/passwd:ro", passwd.display());
    let failures: Vec<String> = IMAGES
        .iter()
        .filter_map(|package| {
            let user = ["--user", "964:964", "-v", mount.as_str()];
            ssh_with(package, &user)
                .err()
                .map(|why| format!("{package}: {why}"))
        })
        .collect();
    block_on(tokio::fs::remove_file(&passwd)).ok();
    assert!(
        failures.is_empty(),
        "ssh fails as uid 964 in:\n{}",
        failures.join("\n")
    );
}

#[cfg(test)]
fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    runtime.block_on(future)
}

fn ssh_in(package: &str) -> Result<(), String> {
    ssh_with(package, &[])
}

fn ssh_with(package: &str, options: &[&str]) -> Result<(), String> {
    let reference = load(package)?;
    let output = Command::new("docker")
        .args(["run", "--rm", "--network", "none", "--entrypoint", "ssh"])
        .args(options)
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
