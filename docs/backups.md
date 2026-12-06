# Backups

A stack backs up its named volumes on a schedule from the `[backup]` table of its `aegis.toml`. The agent of the host copies each listed volume into an `age`-encrypted archive in a directory of that host, keeps the newest few, and reports how the backups stand in `aegis status`. Nothing is ever backed up into git, and the contents of a volume are never logged.

## Declaring backups

```toml
[backup]
volumes = ["data"]

[backup.archive]
destination = "/srv/HD/backup"
recipients = ["age1hostkey...", "age1offlinekey..."]

[backup.schedule]
every = "24h"
keep = 7

[backup.consistency]
stop = false

[backup.consistency.pre_command]
service = "vaultwarden"
command = ["sqlite3", "/data/db.sqlite3", ".backup '/data/db.backup.sqlite3'"]
```

| Key | Required | Meaning |
|-----|----------|---------|
| `volumes` | yes | The named volumes to back up, by their name in `compose.yaml` (`data`, not `aegis-<stack>_data`). There is no default: a volume that is not listed is not backed up. |
| `archive.destination` | yes | Absolute path of a directory on the agent's host. The archives of a stack go to `<destination>/<stack>/`. It may not be inside the repository checkout (the stack reports a failed backup and nothing is copied). |
| `archive.recipients` | yes | One or more public `age1...` keys the archives are encrypted to. Only public keys go in git: list the host's key and an offline backup key, like the recipients of [sops.md](sops.md). The agent holds no private key for backups. |
| `schedule.every` | yes | The time between two backups: a count and a unit (`s`, `m`, `h` or `d`), at least `1m`, such as `30m`, `24h` or `7d`. |
| `schedule.keep` | yes | How many archives of each volume to keep, at least `1`. |
| `consistency.stop` | no | `true` stops the stack's services for the copy and starts them again afterwards. Default `false`. |
| `consistency.pre_command` | no | `service` and `command` (a list of words): a command run with `docker compose exec` in that running service before the copy. |

Unknown keys are an error, blamed on the table that holds them (`backup.schedule: unknown field ...`). `aegis validate` and the agent reject a stack whose `volumes` lists a volume `compose.yaml` does not declare or one Aegis injects for a tailnet node (`tailscale-state-<hostname>`, whose state is not data to keep), and a `pre_command` whose `service` `compose.yaml` does not define. A volume you mark `external: true` has no `aegis-<stack>_` name, so it cannot be backed up this way.

### Consistency

A copy of a volume that an app is writing to can be torn. Choose per stack:

- **A pre-command**, for an app that can write a consistent copy of its own data. For vaultwarden, `sqlite3 ... .backup` writes a consistent `db.backup.sqlite3` next to the live database inside the volume, and the copy that follows includes it. The image must contain the command.
- **`consistency.stop = true`**, for everything else. The services stop, the volume is copied, the services start again. The stack is down for the length of the copy.
- **Neither.** The copy is crash-consistent only: it is what the volume would hold after a power cut. That is enough for many apps and not for a database mid-write.

The pre-command runs first, then the stop. A pre-command that fails cancels the backup. A copy that fails starts a stopped stack again.

Filesystem snapshots (LVM, btrfs, ZFS) are not supported.

## What the agent does

Every minute the agent reads the checkout and visits the stacks of its host that declare `[backup]`. A stack is due when a listed volume has no archive yet or its newest archive is at least `every` old, so the first backup runs within a minute of the stack appearing in the checkout. The archive is the state in `destination`: the agent keeps nothing else, and a restart forgets nothing but the memory of a failure.

For each volume the agent starts a throw-away container with no network. It mounts the volume read-only and the stack's backup directory, and runs `tar` into `age`. The file is written as `<volume>-<unix seconds>.tar.age.partial` and renamed when the copy is complete, so a half-written file is never taken for an archive (the agent deletes leftover `.partial` files). The directory is created readable by its owner only, and so are the files. Retention runs only after every volume was copied: the oldest archives of each volume beyond `keep` are deleted.

A failed backup is tried again after 15 minutes, not every minute. The agent copies one stack at a time and holds the same lock as a reconcile, so a reconcile that arrives during a long copy waits for it.

### The backup image

The copy runs in an image you name in `AEGIS_BACKUP_IMAGE` (see [agent.md](agent.md)). It needs `sh` (with `set -o pipefail`), `tar` and `age`. Without the variable a stack that declares backups reports `AEGIS_BACKUP_IMAGE is not set`. For example, build and pin your own:

```dockerfile
FROM alpine:3.22
RUN apk add --no-cache age
```

When the agent runs in a container, `destination` must be mounted into it at the same path as on the host, because Docker mounts the host path into the copy container.

## Status

`aegis status` shows the backups under each stack of a host, and `GET /v1/fleet` carries them as `backup` in each stack's status:

```text
  hosts/jao-server/vaultwarden  running
    backup  last success 1765000000 (unix)
```

`last success` is the time of the oldest of the volumes' newest archives, in seconds since the Unix epoch (`date -d @1765000000`), or `never` while a volume has none. A backup is **overdue** when a volume's newest archive is older than two intervals. A failed attempt shows its reason, such as `pre-command: docker exited with 1` or `copying `data`: docker exited with 125` (never the output of the command). Overdue and failed backups are findings, so `aegis status` exits non-zero. The status updates when a round of backups changes the standing, and with every reconcile report.

## Restoring

Restore is a manual procedure. You need the archive and an `age` identity (private key) for one of the `recipients`: keep that key offline, on a workstation, and not on the host.

1. Stop the stack so nothing writes to the volume, and so the next reconcile does not start it half-restored. Keep the volume: never `down -v`.

   ```sh
   docker compose -p aegis-vaultwarden stop
   ```

2. Pick the archive. The newest has the largest number: `ls -1 /srv/HD/backup/vaultwarden/`.

3. Decrypt it with the offline key and extract it into the volume. Run this where the key is, with the archive copied there, or pipe it through `ssh`:

   ```sh
   age -d -i backup.key data-1765000000.tar.age \
     | ssh jao-server docker run --rm -i -v aegis-vaultwarden_data:/data busybox \
         sh -c 'find /data -mindepth 1 -delete; tar -C /data -xf -'
   ```

   The `find` empties the volume first, so the result is the archive and nothing else.

4. Start the stack: `aegis sync --host jao-server --stack vaultwarden` (or push a commit), or `docker compose -p aegis-vaultwarden start`. When the pre-command wrote `db.backup.sqlite3`, move it over `db.sqlite3` while the stack is stopped to use the consistent copy.

5. Check the data in the app, then `aegis status`.

`crates/adapters/tests/docker_backup.rs` runs this round trip with the real `tar` and `age`: it backs a volume up, decrypts the archive with a generated key and compares the restored files with the originals. An `aegis restore` command is tracked in [#194](https://github.com/jaoppb/aegis/issues/194).

## Limits

- A stack that fails validation is not backed up until it is fixed.
- A volume that is `external` or has another project's name is not reachable as `aegis-<stack>_<volume>`; the backup fails with `the volume ... does not exist` rather than copying an empty volume.
- The archive is encrypted but the volume is copied whole: anything secret in it is in the archive, readable by whoever holds a private key of the recipients.
- A purged stack's archives are kept: purging deletes volumes, never backups.
