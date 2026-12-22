import { fireEvent, screen, waitFor } from "@testing-library/preact";
import { describe, expect, it } from "vitest";
import { violationsIn } from "./test-axe.ts";
import { fleetAnswers, stubFetch } from "./testing/fixtures.ts";
import { renderAt } from "./testing/render.tsx";
import { storageKey } from "./theme.ts";

const autoTheme = /^Theme: Auto/u;
const darkTheme = /^Theme: Dark/u;
const lightTheme = /^Theme: Light/u;

describe("the dashboard", () => {
  it("moves between screens without reloading the page", async () => {
    stubFetch(fleetAnswers());
    renderAt("/");
    fireEvent.click(await screen.findByRole("link", { name: "jao-server" }));
    expect(globalThis.location.pathname).toBe("/hosts/jao-server");
    expect(await screen.findByText("reported a1b2c3d · 820 ms · agent mapped")).toBeTruthy();
    fireEvent.click(screen.getByRole("link", { name: "Sync" }));
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Sync");
  });

  it("shows the target commit in the header once the fleet is read", async () => {
    stubFetch(fleetAnswers());
    renderAt("/");
    await screen.findByText("1 of 4");
    expect(screen.getByRole("banner").textContent).toContain("target a1b2c3d");
  });

  it("says a page does not exist", async () => {
    stubFetch(fleetAnswers());
    const { container } = renderAt("/nowhere");
    expect(screen.getByText("No such page")).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("cycles the theme from the header and saves it", () => {
    stubFetch(fleetAnswers());
    localStorage.clear();
    renderAt("/");
    fireEvent.click(screen.getByRole("button", { name: autoTheme }));
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    expect(localStorage.getItem(storageKey)).toBe("dark");
    fireEvent.click(screen.getByRole("button", { name: darkTheme }));
    fireEvent.click(screen.getByRole("button", { name: lightTheme }));
    expect(document.documentElement.hasAttribute("data-theme")).toBe(false);
    expect(localStorage.getItem(storageKey)).toBeNull();
  });
});

describe("the dashboard for a screen reader", () => {
  it("titles the tab after the screen and moves focus to its heading after a move", async () => {
    stubFetch(fleetAnswers());
    renderAt("/");
    await screen.findByText("1 of 4");
    expect(document.title).toBe("Fleet · Aegis");
    fireEvent.click(screen.getByRole("link", { name: "jao-server" }));
    const heading = await screen.findByRole("heading", { level: 1, name: "jao-server" });
    expect(document.activeElement).toBe(heading);
    expect(document.title).toBe("jao-server · Aegis");
  });

  it("announces a sync as it starts and as it finishes", async () => {
    stubFetch(fleetAnswers());
    renderAt("/");
    await screen.findByText("1 of 4");
    fireEvent.click(screen.getByRole("button", { name: "Sync all" }));
    expect(screen.getByRole("status").textContent).toBe("Syncing jao-server, nas-01, edge-vps");
    await waitFor(() => expect(screen.getByRole("status").textContent).toBe("The sync finished"));
  });

  it("offers a link that skips to the content", () => {
    stubFetch(fleetAnswers());
    renderAt("/");
    const skip = screen.getByRole("link", { name: "Skip to content" });
    const target = skip.getAttribute("href")?.slice(1) ?? "";
    expect(document.querySelector(`[id="${target}"]`)).not.toBeNull();
  });
});
