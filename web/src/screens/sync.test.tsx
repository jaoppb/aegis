import { fireEvent, screen, within } from "@testing-library/preact";
import { describe, expect, it } from "vitest";
import { violationsIn } from "../test-axe.ts";
import { fleetAnswers, later, ok, problem, stubFetch, synced } from "../testing/fixtures.ts";

import { renderAt } from "../testing/render.tsx";

const everyMappedHost = 3;
const badGateway = 502;

describe("the sync screen", () => {
  it("says no sync has run yet", async () => {
    stubFetch(fleetAnswers());
    const { container } = renderAt("/sync");
    expect(await screen.findByText("No sync run yet")).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("shows every host syncing while the sync runs", async () => {
    stubFetch({ ...fleetAnswers(), "POST /v1/syncs": later().answer });
    const { container } = renderAt("/sync");
    await screen.findAllByRole("option", { name: "nas-01" });
    fireEvent.click(screen.getByRole("button", { name: "Sync all" }));
    expect(await screen.findAllByText("Syncing")).toHaveLength(everyMappedHost);
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("shows each host's result once every host has answered", async () => {
    const sync = later();
    stubFetch({ ...fleetAnswers(), "POST /v1/syncs": sync.answer });
    const { container } = renderAt("/sync");
    await screen.findAllByRole("option", { name: "nas-01" });
    fireEvent.click(screen.getByRole("button", { name: "Sync all" }));
    sync.give(ok, synced);
    expect(await screen.findAllByText("Agent unreachable: connection timed out")).not.toHaveLength(0);
    expect(screen.getByText("Synced")).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("explains a repository that could not be fetched and tries again", async () => {
    stubFetch({ ...fleetAnswers(), "POST /v1/syncs": problem(badGateway, "fetch_failed", "fetch failed") });
    const { container } = renderAt("/sync");
    await screen.findAllByRole("option", { name: "nas-01" });
    fireEvent.click(screen.getByRole("button", { name: "Sync all" }));
    const banner = await screen.findByRole("alert");
    expect(banner.textContent).toContain("Repository could not be fetched (502)");
    expect(within(banner).getByRole("button", { name: "Try again" })).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("syncs the stack picked in the selects", async () => {
    const stub = stubFetch({ ...fleetAnswers(), "POST /v1/hosts/jao-server/syncs": { body: synced, status: ok } });
    renderAt("/sync");
    await screen.findByRole("option", { name: "sharefile" });
    const stack = screen.getByRole("combobox", { name: "Stack to sync" });
    fireEvent.change(stack, { target: { value: "sharefile" } });
    fireEvent.click(screen.getByRole("button", { name: "Sync stack" }));
    expect(await screen.findByText("Synced")).toBeTruthy();
    const posted = stub.mock.calls.find(([path]) => path === "/v1/hosts/jao-server/syncs");
    expect(posted?.[1]?.body).toBe('{"stack":"sharefile"}');
  });
});
