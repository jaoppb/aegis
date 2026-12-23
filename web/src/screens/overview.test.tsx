import { fireEvent, screen, waitFor, within } from "@testing-library/preact";
import { describe, expect, it } from "vitest";
import { violationsIn } from "../test-axe.ts";
import { emptyFleet, fleetAnswers, problem, servedFleet, stubFetch, taggedFleet } from "../testing/fixtures.ts";
import { renderAt } from "../testing/render.tsx";

const hostsLabel = "Hosts";
const forbidden = 403;
const misdirected = 421;
const everyTile = 4;

describe("the overview", () => {
  it("shows the fleet, what needs attention and the image updates", async () => {
    stubFetch(fleetAnswers());
    const { container } = renderAt("/");
    expect(await screen.findByText("1 of 4")).toBeTruthy();
    expect(screen.getByRole("link", { name: "jao-server" }).getAttribute("href")).toBe("/hosts/jao-server");
    expect(screen.getAllByText("Behind the target a1b2c3d")).not.toHaveLength(0);
    expect(screen.getAllByText("Connection timed out, retried every poll")).not.toHaveLength(0);
    expect(screen.getAllByText("Bind mount ./data is not read-only")).not.toHaveLength(0);
    expect(await screen.findAllByText("Image 1.32.7 → 1.33.2, pull request open")).not.toHaveLength(0);
    expect(screen.getByText("live").closest("p")?.textContent).toBe("target a1b2c3d ·live");
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("says what to do when the repository has no hosts", async () => {
    stubFetch(fleetAnswers(emptyFleet));
    const { container } = renderAt("/");
    expect(await screen.findByText("No hosts in the repository")).toBeTruthy();
    expect(screen.getByRole("link", { name: "Read the layout docs" })).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });
});

describe("the overview while it cannot show the fleet", () => {
  it("shows placeholders while the fleet loads", async () => {
    stubFetch({ "GET /v1/fleet/changes": "never", "GET /v1/updates": "never" });
    const { container } = renderAt("/");
    expect(screen.getAllByText("—")).toHaveLength(everyTile);
    expect(screen.getByText(hostsLabel)).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("offers a retry when the controller cannot be reached", async () => {
    stubFetch({ "GET /v1/fleet/changes": "unreachable", "GET /v1/updates": "unreachable" });
    const { container } = renderAt("/");
    const banner = await screen.findByRole("alert");
    expect(banner.textContent).toContain("Controller unreachable");
    expect(within(banner).getByRole("button", { name: "Retry" })).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it.each([
    [forbidden, "not_admitted", "Not an operator"],
    [misdirected, "misdirected", "Wrong address (421)"],
  ])("explains a %i refusal without a retry", async (status, kind, title) => {
    stubFetch({
      "GET /v1/fleet/changes": problem(status, kind, "refused"),
      "GET /v1/updates": problem(status, kind, "refused"),
    });
    const { container } = renderAt("/");
    const banner = await screen.findByRole("alert");
    expect(banner.textContent).toContain(title);
    expect(within(banner).queryByRole("button")).toBeNull();
    expect(await violationsIn(container)).toStrictEqual([]);
  });
});

describe("the overview's sync", () => {
  it("syncs one host from its row and disables every sync button while it runs", async () => {
    stubFetch({ ...fleetAnswers(), "POST /v1/hosts/nas-01/syncs": "never" });
    const { container } = renderAt("/");
    fireEvent.click(await screen.findByRole("button", { name: "Sync nas-01" }));
    expect(await screen.findByText("Syncing")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Sync all" }).getAttribute("aria-disabled")).toBe("true");
    expect(screen.getByRole("button", { name: "Sync jao-server" }).getAttribute("aria-disabled")).toBe("true");
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("reads the fleet and the updates again once a sync has answered", async () => {
    const stub = stubFetch(fleetAnswers());
    renderAt("/");
    await screen.findByText("1 of 4");
    fireEvent.click(screen.getByRole("button", { name: "Sync all" }));
    await screen.findAllByText("Sync of edge-vps failed");
    const reads = (path: string): number => stub.mock.calls.filter(([url]) => String(url).startsWith(path)).length;
    await waitFor(() => expect(reads("/v1/fleet")).toBe(2));
    expect(reads("/v1/updates")).toBe(2);
  });
});

describe("the pages the overview links", () => {
  it("links the tag drift and image update rows of a running stack, not a failed one", async () => {
    stubFetch(fleetAnswers({ ...servedFleet, drift: taggedFleet.drift ?? [] }));
    const { container } = renderAt("/");
    const vault = "Open hosts/jao-server/vaultwarden at vault.example.ts.net/ in a new tab";
    expect(await screen.findByText("Image updates")).toBeTruthy();
    expect(screen.getAllByRole("link", { name: vault })).toHaveLength(2);
    expect(screen.getAllByText("Open")).toHaveLength(2);
    expect(await violationsIn(container)).toStrictEqual([]);
  });
});
