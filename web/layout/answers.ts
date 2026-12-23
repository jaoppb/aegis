// What the controller answers in the layout tests: full 40-character commit ids, as a real one does.
import type { Page, Route } from "@playwright/test";
import type { EventPage, Fleet, StackDiff } from "../src/api.ts";

// Forty characters each, as a real commit id has.
const tens = 4;
const target = "a1b2c3d4e5".repeat(tens);
const reported = "9f8e7d6c5b".repeat(tens);

const events: EventPage["events"] = [
  { commit: target, host: "jao-server", result: "running", seconds_ago: 120, stack: "vaultwarden", took_ms: 1200 },
  { commit: reported, host: "nas-01", result: "failed", seconds_ago: 130, stack: "sharefile", took_ms: 3400 },
];

// A tailnet name longer than a phone is wide.
const tailnet = "a-very-long-tailnet-name-that-does-not-fit-a-phone.ts.net";

const served = (stack: string, path: string): NonNullable<Fleet["served"]>[number] => ({
  host: "jao-server",
  node: stack,
  path,
  service: stack,
  stack: `hosts/jao-server/${stack}`,
  url: `https://${stack}.${tailnet}${path}`,
});

const fleet: Fleet = {
  events,
  hosts: [
    {
      agent: "mapped",
      confirmation: "confirmed",
      host: "jao-server",
      report: {
        commit: target,
        host: "jao-server",
        stacks: [
          { details: [], directory: "hosts/jao-server/vaultwarden", state: "running" },
          { details: [], directory: "hosts/jao-server/sharefile", state: "failed" },
          { details: [], directory: "hosts/jao-server/monitoring", state: "running" },
        ],
        took_ms: 820,
      },
    },
    {
      agent: "mapped",
      confirmation: "pending",
      host: "nas-01",
      report: { commit: reported, host: "nas-01", stacks: [], took_ms: 1400 },
    },
  ],
  refusals: [],
  served: [served("vaultwarden", "/"), served("monitoring", "/grafana"), served("monitoring", "/prometheus")],
  target: { commit: target, rejected: [] },
};

const diff: StackDiff = {
  commits: { reported, target },
  contents: {
    composes: {
      desired: { text: "services:\n  vaultwarden:\n    image: vaultwarden:1.33.2\n" },
      running: { text: "services:\n  vaultwarden:\n    image: vaultwarden:1.32.7\n" },
    },
    overrides: {
      nodes: [{ caddyfile: "vault {\n}\n", compose: "services:\n  ts-vault: {}\n", node: "vault" }],
      source: "tailscale",
      tailnet: "tailnet.ts.net",
    },
  },
  difference: { details: [], kind: "same", reported: "running" },
};

const answers: Readonly<Record<string, unknown>> = {
  "/v1/events": { events, next_cursor: null },
  "/v1/fleet": fleet,
  "/v1/hosts/jao-server/stacks/monitoring/diff": diff,
  "/v1/hosts/jao-server/stacks/vaultwarden/diff": diff,
  "/v1/updates": { bumps: [], services: [] },
};

const notFound = 404;

const answer = async (route: Route): Promise<void> => {
  const body = answers[new URL(route.request().url()).pathname];
  if (body === undefined) {
    await route.fulfill({ json: {}, status: notFound });
    return;
  }
  await route.fulfill({ json: body });
};

/** Answer every `/v1` request of `page` from the fleet above. */
const stubController = async (page: Page): Promise<void> => {
  await page.route("**/v1/**", answer);
};

export { stubController, tailnet, target };
