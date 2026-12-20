# Webhooks

The controller polls the repository every `AEGIS_POLL_SECS`. A webhook makes it look **now**: a push reaches the agents within seconds instead of at the next poll. Polling never stops, so a lost or refused webhook costs at most one poll interval.

A webhook does not carry a commit and does not deploy anything by itself. An accepted one wakes the poll loop, which runs exactly what a poll runs: fetch the followed branch, load the newest commit, tell the hosts that have not confirmed it. Several webhooks that arrive while a look is running coalesce into one more look.

## Turning it on

The tailnet API is only for tailnet peers, and GitHub is not one, so the controller takes webhooks on a **second listener** that serves nothing but `POST /v1/webhooks`. It is off unless both variables are set; setting one without the other stops the controller from starting.

| Variable | Meaning |
|----------|---------|
| `AEGIS_WEBHOOK_LISTEN` | The socket address of the webhook listener, such as `127.0.0.1:7481`. Keep it off the tailnet address of `AEGIS_LISTEN`, and on a loopback address when a proxy or Tailscale Funnel in front of it is the only client. |
| `AEGIS_WEBHOOK_SECRET` (or `AEGIS_WEBHOOK_SECRET_FILE`) | The shared secret that signs the body, either in the variable or in the file its `_FILE` variable names, such as a systemd credential ([systemd.md](systemd.md)); never both. Use a long random value (`openssl rand -hex 32`). It is never logged. |

The route is outside the tailnet check, so the signature is the only thing that admits a request. Anyone who knows the secret can make the controller look at the repository (not deploy something else: it only fetches the followed branch), so keep it out of the repository and rotate it by changing it in both places.

## `POST /v1/webhooks`

The body is read up to 1 MiB. The request must carry `X-Hub-Signature-256: sha256=<hex>`, the HMAC-SHA256 of the **raw body** under the secret, compared in constant time.

`202` means accepted: the controller looks at the repository now. It is also answered, without a look, to an event that is not a push and to a push to another branch than `AEGIS_REPO_BRANCH`. `200` answers a GitHub `ping` (`X-GitHub-Event: ping`) with a valid signature, `400` a push whose body is not JSON with a `ref`, `401` a missing, malformed or wrong signature (`signature_invalid`) and `413` a body over 1 MiB (`too_large`). The route is in the [OpenAPI document](openapi/controller-v1.json) (tag `webhook`).

Every error is a problem body with a `kind` ([controller.md](controller.md#errors)), also for another path (`404`) or method (`405`) on this listener.

With `X-GitHub-Event: push` only a push whose `ref` is `refs/heads/<AEGIS_REPO_BRANCH>` counts. Without that header the body is not read: any request with a valid signature counts, which is the generic webhook.

## From GitHub

In the repository, Settings, Webhooks, Add webhook:

- Payload URL: the public address of the listener (see below) plus `/v1/webhooks`.
- Content type: `application/json`.
- Secret: the value of `AEGIS_WEBHOOK_SECRET`.
- Events: only **Just the push event** (`ping` is also answered).

## From anything else

Sign the body the same way and send it with any HTTP client:

```sh
body='{"ref":"refs/heads/main"}'
signature="sha256=$(printf '%s' "$body" | openssl dgst -sha256 -hmac "$AEGIS_WEBHOOK_SECRET" -hex | sed 's/^.* //')"
curl -X POST https://aegis.tail1234.ts.net:8443/v1/webhooks \
  -H "X-Hub-Signature-256: $signature" --data "$body"
```

Leave `X-GitHub-Event` out so that any body counts, or send `push` with a `ref` to filter by branch.

## Reaching a tailnet-only controller

Two ways, which can be used together.

### Tailscale Funnel

Funnel publishes one local port of a node to the internet. Run it on the node the controller shares (the controller's sidecar), pointing at the webhook listener only:

```sh
tailscale funnel --bg --https=8443 http://127.0.0.1:7481
```

The node needs the `funnel` node attribute in the tailnet policy (Funnel is off until the policy grants it), and the HTTPS certificate feature enabled:

```json
"nodeAttrs": [
  {"target": ["tag:aegis-controller"], "attr": ["funnel"]}
]
```

Funnel serves ports 443, 8443 and 10000. It reaches only `AEGIS_WEBHOOK_LISTEN`, never `AEGIS_LISTEN`, so the API stays on the tailnet. Check what is published with `tailscale funnel status` and stop it with `tailscale funnel --https=8443 off`.

### A relay

When the controller must not be reachable from the internet at all, let the repository's own CI carry the push over the tailnet. Bind `AEGIS_WEBHOOK_LISTEN` to the controller's tailnet address (the same address as `AEGIS_LISTEN`, another port, such as `100.64.0.7:7481`), allow the CI node to reach that port in the tailnet policy, and have a workflow join the tailnet and send a signed generic webhook. Nothing is exposed to the internet, and the signature still admits only the sender that knows the secret.

```yaml
# .github/workflows/aegis-sync.yml
on:
  push:
    branches: [main]
jobs:
  sync:
    runs-on: ubuntu-latest
    steps:
      - uses: tailscale/github-action@v3
        with:
          oauth-client-id: ${{ secrets.TS_OAUTH_CLIENT_ID }}
          oauth-secret: ${{ secrets.TS_OAUTH_SECRET }}
          tags: tag:ci
      - env:
          AEGIS_WEBHOOK_SECRET: ${{ secrets.AEGIS_WEBHOOK_SECRET }}
        run: |
          body='{}'
          signature="sha256=$(printf '%s' "$body" | openssl dgst -sha256 -hmac "$AEGIS_WEBHOOK_SECRET" -hex | sed 's/^.* //')"
          curl --fail -X POST http://aegis-controller:7481/v1/webhooks \
            -H "X-Hub-Signature-256: $signature" --data "$body"
```

The operator route `POST /v1/syncs` is not an alternative for CI: an operator is an untagged node owned by a person ([tailscale-acl.md](tailscale-acl.md#operators)), and a CI runner joins with a tag.
