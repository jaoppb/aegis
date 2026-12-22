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

Use cases report their decisions through the `Events` port of the `application` layer, and one adapter logs each of them under the target `aegis::events` at a level fixed per event.

| Event | Level | Fields |
|-------|-------|--------|
| stack deployed | info | `directory` |
| stack failed to deploy | warn | `directory` |
| stack rejected | warn | `directory`, `count` of violations |
| purge refused | warn | `directory`, `reason` (a fixed kind) |
| purge deferred: paths unverifiable | warn | `directory` |
| node kept by another stack | info | `directory`, `node` |
| purge ended | info | `directory`, `outcome` |
| orphan sweep skipped | info | `cause` (`Scoped` or `UnsafeRejection`) |
| orphan sweep done | info | `count` |
| interrupted stack applied again | info | `directory` |
| interrupted stack not recovered | warn | `directory` |
| commit loaded | info | `commit`, `count` of rejected stacks |
| commit unloadable | warn | `commit`, `count` of violations |
| remote unreachable | warn | none |
| tailscale tags set | info | `host`, `stack`, `node` |
| tags differ and are not allowed for stack nodes | warn | `host`, `stack`, `node` |
| tags not set | warn | `host`, `stack`, `node`, `cause` |
| device list not read (retagging) | warn | `cause` |
| stack prepared (install) | info | `stack`, `files`, `node` |
| start skipped: already running (install) | info | `stack` |
| stack started (install) | info | `stack` |
| stack rendered (render) | info | `stack`, `files` |
| install record kept (render) | info | `state` (`Created`, `Updated` or `Unchanged`) |

The controller also logs, with `tracing` directly, why an agent was not called (`debug`: the host has no agent, or a reconcile is already running on it), that a report was recorded (`info`) and that a call failed (`warn`, with a fixed reason such as `the agent timed out`, never the agent's URL).

## Spans

Use cases never create spans; the call sites do, so events and IO spans nest under the current one:

- `reconcile` (`commit`, and `stack` for a sync of one stack) in the agent, around a reconcile;
- `look` in the controller, around each look at the repository, so the `commit loaded` event is inside it;
- `converge` (`host`, `commit`) around each call to an agent, for a poll or a sync;
- `sync` around each sync route;
- `install` (`host`) around `aegis install`, and `render` (`host`) around `aegis render`.

Two `debug` spans wrap every IO call, so `AEGIS_LOG=debug` shows where time goes. Each prints its duration when it closes:

- `process` has `program` (the name only) and `exit`;
- `http` has `method`, `path` (no host, query or headers) and `status`.

## No secrets

An event carries only identifiers, counts and fixed kinds: the types of the `Events` port have no field that can hold text. A failed stack is logged by its directory; its error text stays in the report sent to the controller. A span never holds the arguments, environment, input or output of `docker`, `git`, `sops` or `tailscale`, and never the URL of a request beyond its path.
