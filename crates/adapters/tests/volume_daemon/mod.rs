//! A fake daemon that keeps volumes as directories.
//!
//! It plays every throw-away container by running its script with the real shell on those
//! directories, so what a copy or a restore does to the data is real. Beside it, a fake compose
//! program logs its arguments.
//!
//! The daemon reads the container states from the files `ids` (one per line) and `state-<id>`
//! (`status exit-code [health]`), fails a script that contains the text of the file `fail-on`, and
//! exits an exec with the number in the file `exec-exit`. A program in the directory `bin` takes
//! the place of the one of the same name, such as `stat` or `chown`.

#![cfg(test)]

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::fake_engine::{FakeEngine, Received, Reply};

/// The containers created so far: their bodies and, once started, how they ended.
#[derive(Default)]
struct Made {
    bodies: HashMap<String, Value>,
    ended: HashMap<String, Ended>,
}

struct Ended {
    code: i32,
    stderr: String,
}

/// The daemon over the files below `root`.
///
/// # Panics
///
/// When the files cannot be read or written.
#[must_use]
pub fn volume_daemon(label: &str, root: &Path) -> FakeEngine {
    let root = root.to_path_buf();
    let made: Mutex<Made> = Mutex::default();
    FakeEngine::start(label, move |call| {
        let mut made = made.lock().unwrap();
        answer(call, &root, &mut made)
    })
}

/// A compose program in `root` that appends its arguments to the file `log`.
///
/// # Panics
///
/// When the files cannot be read or written.
#[must_use]
pub fn compose_program(root: &Path) -> PathBuf {
    let program = root.join("docker-compose");
    let script = format!("#!/bin/sh\necho \"$*\" >> {}\n", root.join("log").display());
    std::fs::write(&program, script).unwrap();
    let executable = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&program, executable).unwrap();
    program
}

fn answer(call: &Received, root: &Path, made: &mut Made) -> Reply {
    match call.segments().as_slice() {
        ["volumes", rest @ ..] => volumes(call, rest, &root.join("volumes")),
        ["containers", "create"] => create(call, made),
        ["containers", "json"] => Reply::found(listing(root)),
        ["containers", identifier, "exec"] if !identifier.is_empty() => {
            Reply::Json(201, json!({ "Id": "exec1" }))
        }
        ["containers", identifier, rest @ ..] => {
            let asked = Asked {
                call,
                identifier,
                rest,
            };
            container(&asked, root, made)
        }
        ["exec", _, "start"] => Reply::Attached,
        ["exec", _, "json"] => Reply::found(exec_state(root)),
        _ => Reply::status(404, "unknown"),
    }
}

fn exec_state(root: &Path) -> Value {
    let code = std::fs::read_to_string(root.join("exec-exit")).unwrap_or_default();
    let code: i64 = code.trim().parse().unwrap_or_default();
    json!({ "Running": false, "ExitCode": code })
}

fn volume(name: &str) -> Value {
    json!({
        "Name": name,
        "Driver": "local",
        "Mountpoint": "/v",
        "Scope": "local",
        "Labels": {},
        "Options": {},
    })
}

fn volumes(call: &Received, rest: &[&str], folder: &Path) -> Reply {
    match (call.method.as_str(), rest) {
        ("POST", ["create"]) => {
            let name = call.body["Name"].as_str().unwrap();
            std::fs::create_dir_all(folder.join(name)).unwrap();
            Reply::Json(201, volume(name))
        }
        ("GET", [name]) if folder.join(name).is_dir() => Reply::found(volume(name)),
        ("DELETE", [name]) if folder.join(name).is_dir() => {
            std::fs::remove_dir_all(folder.join(name)).unwrap();
            Reply::empty()
        }
        _ => Reply::status(404, "no such volume"),
    }
}

fn create(call: &Received, made: &mut Made) -> Reply {
    let identifier = format!("tmp{}", made.bodies.len());
    made.bodies.insert(identifier.clone(), call.body.clone());
    Reply::Json(201, json!({ "Id": identifier, "Warnings": [] }))
}

/// A request about one container: which, and what is asked of it.
struct Asked<'call> {
    call: &'call Received,
    identifier: &'call str,
    rest: &'call [&'call str],
}

fn container(asked: &Asked<'_>, root: &Path, made: &mut Made) -> Reply {
    if let Some(body) = made.bodies.get(asked.identifier).cloned() {
        return throwaway(asked, &body, Life { root, made });
    }
    match (asked.call.method.as_str(), asked.rest) {
        ("GET", ["json"]) => Reply::found(described(asked.identifier, root)),
        _ => Reply::status(404, "no such container"),
    }
}

/// The life of a throw-away container, started by playing its command.
struct Life<'made> {
    root: &'made Path,
    made: &'made mut Made,
}

fn throwaway(asked: &Asked<'_>, body: &Value, mut life: Life<'_>) -> Reply {
    let identifier = asked.identifier;
    match (asked.call.method.as_str(), asked.rest) {
        ("POST", ["start"]) => start(identifier, body, &mut life),
        ("POST", ["wait"]) => {
            let code = life.made.ended[identifier].code;
            Reply::found(json!({ "StatusCode": code }))
        }
        ("GET", ["logs"]) => Reply::Stderr(life.made.ended[identifier].stderr.clone()),
        _ => Reply::empty(),
    }
}

fn start(identifier: &str, body: &Value, life: &mut Life<'_>) -> Reply {
    let ended = play(body, life.root);
    life.made.ended.insert(identifier.to_owned(), ended);
    Reply::empty()
}

/// Every `text` of the command with each mount target replaced by the directory behind it.
fn play(body: &Value, root: &Path) -> Ended {
    let command: Vec<&str> = strings(&body["Cmd"]);
    let failing = std::fs::read_to_string(root.join("fail-on")).unwrap_or_default();
    if !failing.is_empty() && command.iter().any(|each| each.contains(&failing)) {
        return Ended {
            code: 3,
            stderr: "SECRET-DATA".to_owned(),
        };
    }
    let mounts = mounts(body, root);
    let replaced = command.iter().map(|word| {
        mounts
            .iter()
            .fold((*word).to_owned(), |text, mount| on_the_host(&text, mount))
    });
    let replaced: Vec<String> = replaced.collect();
    let mut shell = Command::new("bash");
    shell
        .args(&replaced)
        .env("PATH", path_with(&root.join("bin")));
    let output = shell.output().unwrap();
    Ended {
        code: output.status.code().unwrap_or(-1),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// The `PATH` of a script, with `first` searched before the rest.
fn path_with(first: &Path) -> OsString {
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let rest = std::env::split_paths(&inherited);
    let all = std::iter::once(first.to_path_buf()).chain(rest);
    std::env::join_paths(all).unwrap()
}

/// What goes where the target of `mount` was, before `piece`.
fn put_before<'mount>(piece: &str, mount: &'mount Mount) -> &'mount str {
    let named = piece.starts_with(|next: char| next.is_alphanumeric() || "-_.".contains(next));
    if named { &mount.target } else { &mount.host }
}

/// `text` with every whole path of `mount`'s target replaced: a target that is only the start of a
/// name, as `/data` in `/out/data-7`, stays.
fn on_the_host(text: &str, mount: &Mount) -> String {
    let mut pieces = text.split(&mount.target);
    let first = pieces.next().unwrap_or_default().to_owned();
    pieces.fold(first, |replaced, piece| {
        replaced + put_before(piece, mount) + piece
    })
}

struct Mount {
    target: String,
    host: String,
}

/// The mounts of a container; a named volume is a directory below `volumes`, created when missing.
fn mounts(body: &Value, root: &Path) -> Vec<Mount> {
    let binds = strings(&body["HostConfig"]["Binds"]);
    binds.iter().map(|bind| mount(bind, root)).collect()
}

fn mount(bind: &str, root: &Path) -> Mount {
    let mut parts = bind.split(':');
    let source = parts.next().unwrap();
    let target = parts.next().unwrap().to_owned();
    let host = if source.starts_with('/') {
        source.to_owned()
    } else {
        let folder = root.join("volumes").join(source);
        std::fs::create_dir_all(&folder).unwrap();
        folder.display().to_string()
    };
    Mount { target, host }
}

fn strings(value: &Value) -> Vec<&str> {
    let each = value.as_array().into_iter().flatten();
    each.filter_map(Value::as_str).collect()
}

/// The containers of the stack, from the file `ids`.
fn listing(root: &Path) -> Value {
    let ids = std::fs::read_to_string(root.join("ids")).unwrap_or_default();
    let each = ids.split_whitespace().map(|each| json!({ "Id": each }));
    Value::Array(each.collect())
}

/// The container `identifier` as its `state-<id>` file describes it.
fn described(identifier: &str, root: &Path) -> Value {
    let line = std::fs::read_to_string(root.join(format!("state-{identifier}"))).unwrap();
    let mut words = line.split_whitespace();
    let status = words.next().unwrap();
    let code: i64 = words.next().unwrap().parse().unwrap();
    let mut state = json!({ "Status": status, "ExitCode": code });
    if let Some(health) = words.next() {
        state["Health"] = json!({ "Status": health });
    }
    json!({ "Id": identifier, "State": state })
}
