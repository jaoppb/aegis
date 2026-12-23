import { fireEvent, screen } from "@testing-library/preact";
import { describe, expect, it } from "vitest";
import type { Fleet } from "../api.ts";
import { violationsIn } from "../test-axe.ts";
import { fleet, fleetAnswers, servedFleet, stubFetch } from "../testing/fixtures.ts";
import { renderAt } from "../testing/render.tsx";

const bareFleet: Fleet = {
  ...fleet,
  hosts: [
    {
      agent: "mapped",
      confirmation: "confirmed",
      host: "nas-01",
      report: { commit: "a1b2c3d", host: "nas-01", stacks: [] },
    },
  ],
  target: { commit: "a1b2c3d", rejected: [] },
};

describe("the host screen", () => {
  it("shows the host's report, stacks and recent events", async () => {
    stubFetch(fleetAnswers());
    const { container } = renderAt("/hosts/jao-server");
    expect(await screen.findByText("reported a1b2c3d · 820 ms · agent mapped")).toBeTruthy();
    expect(screen.getByText("hosts/jao-server/sharefile")).toBeTruthy();
    expect(screen.getByText("hosts/jao-server/pihole")).toBeTruthy();
    expect(screen.getAllByText("Unanswered")).not.toHaveLength(0);
    expect(screen.getByRole("link", { name: "Fleet" }).getAttribute("href")).toBe("/");
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("says what to do when the host has no stacks", async () => {
    stubFetch(fleetAnswers(bareFleet));
    const { container } = renderAt("/hosts/nas-01");
    expect(await screen.findByText("No stacks on this host")).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("shows placeholders while the fleet loads", async () => {
    stubFetch({ "GET /v1/fleet/changes": "never" });
    const { container } = renderAt("/hosts/jao-server");
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("jao-server");
    expect(screen.getByText("Stacks")).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("explains a host without an agent and leads back to the fleet", async () => {
    stubFetch(fleetAnswers());
    const { container } = renderAt("/hosts/lab-pi");
    expect((await screen.findByRole("alert")).textContent).toContain("No agent for lab-pi");
    expect(await violationsIn(container)).toStrictEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Back to fleet" }));
    expect(await screen.findByText("1 of 4")).toBeTruthy();
  });

  it("explains a host the repository does not declare", async () => {
    stubFetch(fleetAnswers());
    renderAt("/hosts/ghost");
    expect((await screen.findByRole("alert")).textContent).toContain("No host named ghost");
  });

  it("opens a stack's diff from its row", async () => {
    stubFetch(fleetAnswers());
    renderAt("/hosts/jao-server");
    fireEvent.click(await screen.findByRole("button", { name: "View diff of hosts/jao-server/vaultwarden" }));
    expect(globalThis.location.pathname).toBe("/hosts/jao-server/stacks/vaultwarden");
  });

  it("links the pages of its running stacks and no others", async () => {
    stubFetch(fleetAnswers(servedFleet));
    const { container } = renderAt("/hosts/jao-server");
    const vault = "Open hosts/jao-server/vaultwarden at vault.example.ts.net/ in a new tab";
    expect(await screen.findByRole("link", { name: vault })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Open hosts/jao-server/monitoring" })).toBeTruthy();
    expect(screen.getAllByText("Open")).toHaveLength(2);
    expect(await violationsIn(container)).toStrictEqual([]);
  });
});
