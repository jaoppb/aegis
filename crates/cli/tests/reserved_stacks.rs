//! `aegis validate` checks the committed `aegis/agent` and `aegis/controller` stacks against the
//! fleet: backup mounts, the push settings, `_FILE` paths and the webhook secret.

pub mod temp_root;
use temp_root::TempRoot;

use aegis::exit::Exit;
use aegis::run;

#[cfg(test)]
fn words(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_owned).collect()
}

#[cfg(test)]
fn repo(name: &str, files: &[(&str, &str)]) -> TempRoot {
    let root = TempRoot::new(&format!("reserved-{name}"));
    for (path, text) in files {
        let target = root.join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, text).unwrap();
    }
    root
}

const SEALED: &str =
    include_str!("../../../tests/fixtures/validation/secret-files/hosts/host/pass/secrets/db.yaml");

const WEB: &str = "services:\n  web:\n    image: nginx:1.27\n";

const BACKUP: &str = r#"
[backup]
volumes = ["data"]

[backup.archive]
destination = "/srv/backup"
recipients = ["age1hostkey0"]

[backup.schedule]
every = "24h"
keep = 7
"#;

const BACKED_UP: &str = "services:\n  web:\n    image: nginx:1.27\n    volumes:\n      - data:/data\nvolumes:\n  data: {}\n";

#[cfg(test)]
fn agent(body: &str) -> String {
    format!("services:\n  agent:\n    image: ghcr.io/jaoppb/aegis-agent:0.2.4\n{body}")
}

#[cfg(test)]
fn controller(body: &str) -> String {
    format!("services:\n  controller:\n    image: ghcr.io/jaoppb/aegis-controller:0.2.4\n{body}")
}

#[cfg(test)]
fn validated(name: &str, extra: &[(&str, &str)]) -> (Exit, String) {
    let mut files = vec![
        ("hosts/h/web/compose.yaml", BACKED_UP),
        ("hosts/h/web/aegis.toml", BACKUP),
    ];
    files.extend_from_slice(extra);
    let root = repo(name, &files);
    let output = run(&words(&format!("validate {}", root.display())));
    (output.exit(), output.out().to_owned())
}

#[cfg(test)]
fn controller_only(name: &str, body: &str) -> (Exit, String) {
    let text = controller(body);
    let root = repo(name, &[("aegis/controller/compose.yaml", &text)]);
    let output = run(&words(&format!("validate {}", root.display())));
    (output.exit(), output.out().to_owned())
}

#[test]
fn a_backup_destination_the_agent_mounts_at_the_same_path_passes() {
    let text = agent(
        "    environment:\n      AEGIS_BACKUP_IMAGE: ghcr.io/jaoppb/aegis-backup:0.2.4\n    volumes:\n      - /srv/backup:/srv/backup\n",
    );
    let (exit, out) = validated("mounted", &[("aegis/agent/compose.yaml", &text)]);
    assert_eq!(exit, Exit::Clean, "{out}");
}

#[test]
fn a_backup_destination_the_agent_does_not_mount_is_refused() {
    let text = agent("    environment:\n      AEGIS_BACKUP_IMAGE: backup:1\n");
    let (exit, out) = validated("unmounted", &[("aegis/agent/compose.yaml", &text)]);
    assert_eq!(exit, Exit::Found);
    assert!(out.contains("invalid aegis/agent"), "{out}");
    assert!(out.contains("backs up to `/srv/backup`"), "{out}");
    assert!(out.contains("host `h`"), "{out}");
}

#[test]
fn a_backup_destination_mounted_at_another_path_is_refused() {
    let text = agent(
        "    environment:\n      AEGIS_BACKUP_IMAGE: backup:1\n    volumes:\n      - /srv/backup:/backup\n",
    );
    let (exit, _) = validated("elsewhere", &[("aegis/agent/compose.yaml", &text)]);
    assert_eq!(exit, Exit::Found);
}

#[test]
fn a_parent_directory_mounted_at_the_same_path_covers_the_destination() {
    let text = agent(
        "    environment:\n      AEGIS_BACKUP_IMAGE: backup:1\n    volumes:\n      - /srv:/srv\n",
    );
    let (exit, out) = validated("parent", &[("aegis/agent/compose.yaml", &text)]);
    assert_eq!(exit, Exit::Clean, "{out}");
}

#[test]
fn a_fleet_with_backups_needs_the_backup_image_in_the_agent() {
    let text = agent("    volumes:\n      - /srv/backup:/srv/backup\n");
    let (exit, out) = validated("no-image", &[("aegis/agent/compose.yaml", &text)]);
    assert_eq!(exit, Exit::Found);
    assert!(out.contains("AEGIS_BACKUP_IMAGE"), "{out}");
}

#[test]
fn an_agent_stack_without_backups_in_the_fleet_needs_neither() {
    let text = agent("");
    let root = repo(
        "no-backup",
        &[
            ("hosts/h/web/compose.yaml", WEB),
            ("aegis/agent/compose.yaml", &text),
        ],
    );
    let output = run(&words(&format!("validate {}", root.display())));
    assert_eq!(output.exit(), Exit::Clean, "{}", output.out());
}

#[test]
fn the_push_settings_are_all_set_or_none() {
    let partial = "    environment:\n      AEGIS_PUSH_URL: git@github.com:me/infra.git\n";
    let (exit, out) = controller_only("push-partial", partial);
    assert_eq!(exit, Exit::Found);
    assert!(out.contains("AEGIS_PUSH_WORKDIR"), "{out}");
    assert!(out.contains("AEGIS_GITHUB_TOKEN_FILE"), "{out}");
    let (exit, out) = controller_only("push-none", "");
    assert_eq!(exit, Exit::Clean, "{out}");
}

#[test]
fn the_whole_push_trio_with_its_secret_passes() {
    let body = "    environment:\n      AEGIS_PUSH_URL: git@github.com:me/infra.git\n      AEGIS_PUSH_WORKDIR: /var/lib/aegis/push\n      AEGIS_GITHUB_TOKEN_FILE: /run/secrets/github-token\n    secrets:\n      - github-token\nsecrets:\n  github-token:\n    file: github-token.yaml\n";
    let root = repo(
        "push-all",
        &[
            ("aegis/controller/compose.yaml", &controller(body)),
            ("aegis/controller/github-token.yaml", SEALED),
        ],
    );
    let output = run(&words(&format!("validate {}", root.display())));
    assert_eq!(output.exit(), Exit::Clean, "{}", output.out());
}

#[test]
fn a_file_variable_that_is_not_mounted_or_a_declared_secret_is_refused() {
    let body = "    environment:\n      AEGIS_WEBHOOK_LISTEN: 0.0.0.0:9000\n      AEGIS_WEBHOOK_SECRET_FILE: /run/secrets/hook\n";
    let (exit, out) = controller_only("file-unmounted", body);
    assert_eq!(exit, Exit::Found);
    assert!(out.contains("AEGIS_WEBHOOK_SECRET_FILE"), "{out}");
    assert!(out.contains("/run/secrets/hook"), "{out}");
}

#[test]
fn a_file_variable_below_a_mount_passes() {
    let body = "    environment:\n      AEGIS_WEBHOOK_LISTEN: 0.0.0.0:9000\n      AEGIS_WEBHOOK_SECRET_FILE: /etc/aegis/hook\n    volumes:\n      - /etc/aegis:/etc/aegis:ro\n";
    let (exit, out) = controller_only("file-mounted", body);
    assert_eq!(exit, Exit::Clean, "{out}");
}

#[test]
fn a_webhook_listener_without_a_secret_is_refused() {
    let body = "    environment:\n      AEGIS_WEBHOOK_LISTEN: 0.0.0.0:9000\n";
    let (exit, out) = controller_only("hook-bare", body);
    assert_eq!(exit, Exit::Found);
    assert!(out.contains("AEGIS_WEBHOOK_LISTEN"), "{out}");
}

#[test]
fn a_webhook_listener_with_a_plain_secret_passes() {
    let body = "    environment:\n      AEGIS_WEBHOOK_LISTEN: 0.0.0.0:9000\n      AEGIS_WEBHOOK_SECRET: s3cret\n";
    let (exit, out) = controller_only("hook-secret", body);
    assert_eq!(exit, Exit::Clean, "{out}");
}

#[test]
fn the_environment_list_form_is_read_too() {
    let body = "    environment:\n      - AEGIS_WEBHOOK_LISTEN=0.0.0.0:9000\n";
    let (exit, _) = controller_only("hook-list", body);
    assert_eq!(exit, Exit::Found);
}

const HOME_MOUNT: &str =
    "services:\n  web:\n    image: x\n    volumes:\n      - ${AEGIS_HOST_HOME}/data:/data\n";

#[test]
fn the_host_values_come_from_the_committed_agent_stack() {
    let text = agent("    environment:\n      AEGIS_HOST_HOME: /home/jao\n");
    let files = [
        ("hosts/h/web/compose.yaml", HOME_MOUNT),
        ("aegis/agent/compose.yaml", &text),
    ];
    let root = repo("host-from-agent", &files);
    let output = run(&words(&format!("validate {}", root.display())));
    assert_eq!(output.exit(), Exit::Clean, "{}", output.out());
}

#[test]
fn a_host_value_of_the_agent_stack_that_does_not_fit_is_a_failure() {
    let text = agent("    environment:\n      AEGIS_HOST_HOME: jao\n");
    let files = [
        ("hosts/h/web/compose.yaml", HOME_MOUNT),
        ("aegis/agent/compose.yaml", &text),
    ];
    let root = repo("bad-agent-value", &files);
    let output = run(&words(&format!("validate {}", root.display())));
    assert_eq!(output.exit(), Exit::Failed);
    assert!(output.err().contains("aegis/agent"), "{}", output.err());
}

#[test]
fn host_value_flags_override_the_agent_stack() {
    let text = agent("    environment:\n      AEGIS_HOST_HOME: /home/jao\n");
    let files = [
        ("hosts/h/web/compose.yaml", HOME_MOUNT),
        ("aegis/agent/compose.yaml", &text),
    ];
    let root = repo("flag-wins", &files);
    let line = format!(
        "validate {} --host-value AEGIS_HOST_HOME=jao",
        root.display()
    );
    assert_eq!(run(&words(&line)).exit(), Exit::Failed);
}

#[test]
fn a_secret_from_a_variable_is_a_file_under_run_secrets_and_an_external_one_is_not() {
    let body = "    environment:\n      AEGIS_WEBHOOK_LISTEN: 0.0.0.0:9000\n      AEGIS_WEBHOOK_SECRET_FILE: /run/secrets/hook\n    secrets:\n      - hook\nsecrets:\n  hook:\n";
    let (exit, out) = controller_only("file-variable", &format!("{body}    environment: HOOK\n"));
    assert_eq!(exit, Exit::Clean, "{out}");
    let (exit, out) = controller_only("file-external", &format!("{body}    external: true\n"));
    assert_eq!(exit, Exit::Found);
    assert!(out.contains("/run/secrets/hook"), "{out}");
}
