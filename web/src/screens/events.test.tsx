import { fireEvent, screen } from "@testing-library/preact";
import { describe, expect, it } from "vitest";
import { violationsIn } from "../test-axe.ts";
import { emptyPage, firstPage, fleetAnswers, olderPage, problem, stubFetch } from "../testing/fixtures.ts";
import { renderAt } from "../testing/render.tsx";

const ok = 200;
const unavailable = 503;
const unanswered = /Unanswered/u;
const filteredRequest = `/v1/events?${new URLSearchParams({ limit: "50", result: "failed" }).toString()}`;

describe("the events screen", () => {
  it("shows the newest events and loads older ones", async () => {
    const stub = stubFetch({ ...fleetAnswers(), "GET /v1/events": { body: firstPage, status: ok } });
    const { container } = renderAt("/events");
    expect(await screen.findAllByText(unanswered)).not.toHaveLength(0);
    expect(await violationsIn(container)).toStrictEqual([]);
    stub.mockClear();
    stubFetch({ ...fleetAnswers(), "GET /v1/events": { body: olderPage, status: ok } });
    fireEvent.click(screen.getByRole("button", { name: "Load older events" }));
    expect(await screen.findAllByText("Purged")).not.toHaveLength(0);
    expect(screen.queryByRole("button", { name: "Load older events" })).toBeNull();
  });

  it("filters by result and keeps the filter in the address", async () => {
    const stub = stubFetch({ ...fleetAnswers(), "GET /v1/events": { body: firstPage, status: ok } });
    renderAt("/events");
    await screen.findAllByText(unanswered);
    fireEvent.change(screen.getByRole("combobox", { name: "Result" }), { target: { value: "Result: failed" } });
    expect(globalThis.location.search).toBe("?result=failed");
    await screen.findAllByText(unanswered);
    const asked = stub.mock.calls.map(([url]) => String(url)).filter((url) => url.startsWith("/v1/events"));
    expect(asked.at(-1)).toBe(filteredRequest);
  });

  it("says when there are no events yet and offers a sync", async () => {
    stubFetch({ ...fleetAnswers(), "GET /v1/events": { body: emptyPage, status: ok } });
    const { container } = renderAt("/events");
    expect(await screen.findByText("No events yet")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Sync all" })).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("shows placeholders while the history loads", async () => {
    stubFetch({ ...fleetAnswers(), "GET /v1/events": "never" });
    const { container } = renderAt("/events");
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Events");
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("says the history could not be read and offers a retry", async () => {
    stubFetch({ ...fleetAnswers(), "GET /v1/events": problem(unavailable, "internal", "boom") });
    const { container } = renderAt("/events");
    expect((await screen.findByRole("alert")).textContent).toContain("Could not load events");
    expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });
});
