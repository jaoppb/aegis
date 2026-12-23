import { fireEvent, render, screen } from "@testing-library/preact";
import type { VNode } from "preact";
import { describe, expect, it, vi } from "vitest";
import { violationsIn } from "../test-axe.ts";
import { EventEntry } from "./event-entry.tsx";
import { HostRow } from "./host-row.tsx";
import { StackRow } from "./stack-row.tsx";
import { SyncResultRow } from "./sync-result-row.tsx";

describe("the host row", () => {
  it("shows the host's columns and syncs it", async () => {
    const onSync = vi.fn<() => void>();
    const { container } = render(
      <HostRow
        commit="a1b2c3d"
        detail="All stacks running"
        host="jao-server"
        onSync={onSync}
        stacks="6 stacks"
        status={{ kind: "ok", label: "Converged" }}
        took="820 ms"
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Sync jao-server" }));
    expect(onSync).toHaveBeenCalledTimes(1);
    expect(screen.getByText("a1b2c3d · 6 stacks · 820 ms · All stacks running")).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("disables Sync while the host syncs and has no button without an action", async () => {
    const { container, rerender } = render(
      <HostRow
        commit="9f8e7d6"
        detail="Behind the target"
        host="nas-01"
        onSync={vi.fn<() => void>()}
        stacks="3 stacks"
        status={{ kind: "warn", label: "Behind" }}
        syncing={true}
        took="1.1 s"
      />,
    );
    expect(screen.getByRole("button", { name: "Sync nas-01" }).getAttribute("aria-disabled")).toBe("true");
    rerender(
      <HostRow
        commit="9f8e7d6"
        detail="Behind the target"
        host="nas-01"
        stacks="3 stacks"
        status={{ kind: "warn", label: "Behind" }}
        took="1.1 s"
      />,
    );
    expect(screen.queryByRole("button")).toBeNull();
    expect(await violationsIn(container)).toStrictEqual([]);
  });
});

describe("the stack row", () => {
  it("shows the stack and its action", async () => {
    const onClick = vi.fn<() => void>();
    const { container } = render(
      <StackRow
        action={{ label: "View diff", onClick }}
        detail="Up since a1b2c3d"
        directory="hosts/jao-server/vaultwarden"
        status={{ kind: "ok", label: "Running" }}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "View diff of hosts/jao-server/vaultwarden" }));
    expect(onClick).toHaveBeenCalledTimes(1);
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("has no action when none is given", async () => {
    const { container } = render(
      <StackRow
        detail="compose up failed: port 8080 in use"
        directory="hosts/nas-01/sharefile"
        status={{ kind: "danger", label: "Failed" }}
      />,
    );
    expect(screen.queryByRole("button")).toBeNull();
    expect(await violationsIn(container)).toStrictEqual([]);
  });
});

describe("the event entry", () => {
  it("shows an event's columns", async () => {
    const { container } = render(
      <EventEntry
        age="2 min ago"
        commit="a1b2c3d"
        duration="1.2 s"
        host="jao-server"
        result={{ kind: "ok", label: "Running" }}
        stack="vaultwarden"
      />,
    );
    expect(screen.getByText("vaultwarden")).toBeTruthy();
    expect(screen.getByText("2 min ago · a1b2c3d · 1.2 s")).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });
});

describe("the event entry of no stack", () => {
  it("is titled by its host alone on narrow", () => {
    render(
      <EventEntry
        age="14 min ago"
        commit="9f8e7d6"
        duration="-"
        host="edge-vps"
        result={{ kind: "neutral", label: "Unanswered" }}
        stack="-"
      />,
    );
    expect(screen.getAllByText("edge-vps")).not.toHaveLength(0);
    expect(screen.queryByText("edge-vps / -")).toBeNull();
  });
});

describe("the sync result row", () => {
  it.each([
    ["Synced", "ok"],
    ["Failed", "danger"],
    ["Syncing", "neutral"],
  ] as const)("shows a %s host", async (label, kind) => {
    const { container } = render(
      <SyncResultRow duration="2.1 s" host="jao-server" result={{ kind, label }} stacks="6 stacks" summary="Done" />,
    );
    expect(screen.getByText(label)).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });
});

const link = (node: string, path: string): { address: string; service: string; url: string } => ({
  address: `${node}.example.ts.net${path}`,
  service: node,
  url: `https://${node}.example.ts.net${path}`,
});

const servedRow = (links: readonly ReturnType<typeof link>[]): VNode => (
  <StackRow
    detail="Up since a1b2c3d"
    directory="hosts/jao-server/monitoring"
    links={links}
    status={{ kind: "ok", label: "Running" }}
  />
);

const twoRoutes = [link("monitoring", "/grafana"), link("monitoring", "/prometheus")];

describe("the open control", () => {
  it("is a link to the page in a new tab for one route", async () => {
    const { container } = render(servedRow([link("vault", "/")]));
    const open = screen.getByRole("link", {
      name: "Open hosts/jao-server/monitoring at vault.example.ts.net/ in a new tab",
    });
    expect(open.textContent).toBe("Open");
    expect(open.getAttribute("href")).toBe("https://vault.example.ts.net/");
    expect(open.getAttribute("target")).toBe("_blank");
    expect(open.getAttribute("rel")).toBe("noopener noreferrer");
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("discloses a link for each of several routes", async () => {
    const { container } = render(servedRow(twoRoutes));
    const button = screen.getByRole("button", { name: "Open hosts/jao-server/monitoring" });
    expect(button.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByRole("link")).toBeNull();
    fireEvent.click(button);
    expect(button.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getAllByRole("link").map((each) => [each.textContent, each.getAttribute("target")])).toStrictEqual([
      ["monitoring.example.ts.net/grafana", "_blank"],
      ["monitoring.example.ts.net/prometheus", "_blank"],
    ]);
    expect(container.querySelector(`[id="${button.getAttribute("aria-controls")}"] a`)).toBeTruthy();
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("closes on Escape and gives the focus back to its button", () => {
    render(servedRow(twoRoutes));
    const button = screen.getByRole("button", { name: "Open hosts/jao-server/monitoring" });
    fireEvent.click(button);
    const [first] = screen.getAllByRole("link");
    first?.focus();
    fireEvent.keyDown(first ?? button, { key: "Escape" });
    expect(screen.queryByRole("link")).toBeNull();
    expect(document.activeElement).toBe(button);
  });

  it("closes on a press outside it, and on a second press of the button", () => {
    render(servedRow(twoRoutes));
    const button = screen.getByRole("button", { name: "Open hosts/jao-server/monitoring" });
    fireEvent.click(button);
    fireEvent.pointerDown(screen.getByText("Running"));
    expect(screen.queryByRole("link")).toBeNull();
    fireEvent.click(button);
    fireEvent.click(button);
    expect(screen.queryByRole("link")).toBeNull();
  });

  it("is absent for a stack with no route", () => {
    render(servedRow([]));
    expect(screen.queryByText("Open")).toBeNull();
  });
});
