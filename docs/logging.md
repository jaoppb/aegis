# Logging

Aegis logs on `tracing`. The agent, the controller and the CLI write to standard error, one line per event, without colours. The level and the format come from the environment.

## Configuration

| Variable | Meaning |
|----------|---------|
| `AEGIS_LOG` | A filter in `tracing` directive syntax: a level (`debug`) or targets with levels (`info,aegis_adapters=debug`). Default `info` for the agent and the controller, `warn` for the CLI. `RUST_LOG` is ignored. |
| `AEGIS_LOG_FORMAT` | `human` (default) or `json`, one JSON object per line. |

A value that is not valid stops the binary at start-up with an error naming the variable (the CLI exits `2`).

The CLI keeps `warn` by default so a command prints only what it was asked for. The step lines of `aegis install` (`aegis install` prints when each step begins and ends) are output for the person running it and appear at every `AEGIS_LOG` level; the events below are the decisions the install and the render took.

## Events

Decisions are reported through the `Events` port of the `application` layer, by the use cases and by the controller adapter for what it asks of Tailscale and for its watch for newer images, and one adapter logs each of them under the target `aegis::events` at a level fixed per event. The `Event` column is the message of the log line. A test (`crates/adapters/tests/logging.rs`) fails when this table and the adapter differ.

| Event | Level | Fields |
|-------|-------|--------|
| stack deployed | info | `directory` |
| stack failed to deploy | warn | `directory` |
| stack rejected | warn | `directory`, `count` (violations) |
| purge refused | warn | `directory`, `reason` (a fixed kind) |
| purge deferred: paths unverifiable | warn | `directory` |
| node kept by another stack | info | `directory`, `node` |
| purge ended | info | `directory`, `outcome` |
| orphan sweep skipped | info | `cause` (`Scoped` or `UnsafeRejection`) |
| orphan sweep done | info | `count` |
| interrupted stack applied again | info | `directory` |
| interrupted stack not recovered | warn | `directory` |
| commit loaded | info | `commit`, `count` (rejected stacks) |
| commit unloadable | warn | `commit`, `count` (violations) |
| remote unreachable | warn | none |
| agent call skipped | debug | `host`, `kind` (the host has no agent, or a call to it is already running) |
| report recorded | info | `host` |
| agent call failed | warn | `host`, `kind` (a fixed kind such as `Timeout`) |
| stack prepared | info | `stack`, `files`, `node` |
| start skipped: already running | info | `stack` |
| stack started | info | `stack` |
| stack rendered | info | `stack`, `files` |
| install record kept | info | `state` (`Created`, `Updated` or `Unchanged`) |
| advertised routes wait for approval | warn | `host`, `stack`, `node`, `kind` |
| tailscale refused to mint a key | warn | `host`, `stack`, `node`, `cause` |
| tailscale did not delete a node | warn | `host`, `node`, `cause` |
| tailscale tags set | info | `host`, `stack`, `node` |
| tailscale tags differ and are not allowed for stack nodes | warn | `host`, `stack`, `node` |
| tailscale did not set the tags | warn | `host`, `stack`, `node`, `cause` |
| tailscale did not answer the device read | warn | `cause` |
| tailscale did not answer the approval read | warn | `cause` |
| update check waiting for the first commit | info | none |

## Spans

Use cases never create spans; the call sites do, so events and IO spans nest under the current one:

- `reconcile` (`commit`, and `stack` for a sync of one stack) in the agent, around a reconcile;
- `look` in the controller, around each look at the repository, so the `commit loaded` event is inside it;
- `converge` (`host`, `commit`) around each call to an agent, for a poll or a sync;
- `probe` (`host`) around the health check, after a poll, of an agent that has confirmed the target commit;
- `sync` around each sync route;
- `install` (`host`) around `aegis install`, and `render` (`host`) around `aegis render`.

Two `debug` spans wrap every IO call, so `AEGIS_LOG=debug` shows where time goes. Each prints its duration when it closes:

- `process` has `program` (the name only) and `exit`;
- `http` has `method`, `path` (no host, query or headers) and `status`.

## No secrets

An event carries only identifiers, counts and fixed kinds: the types of the `Events` port have no field that can hold text. A failed stack is logged by its directory; its error text stays in the report sent to the controller. A span never holds the arguments, environment, input or output of `docker`, `git` or `tailscale`, and never the URL of a request beyond its path.
