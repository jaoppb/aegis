import { fireEvent, render, screen } from "@testing-library/preact";
import { describe, expect, it, vi } from "vitest";
import { violationsIn } from "../test-axe.ts";
import type { Theme } from "../theme.ts";
import { AppHeader } from "./app-header.tsx";
import { ThemeToggle } from "./theme-toggle.tsx";

const targetText = /^target/u;

describe("the theme toggle", () => {
  it.each([
    ["auto", "Theme: Auto (follows the system). Switch to Dark"],
    ["dark", "Theme: Dark. Switch to Light"],
    ["light", "Theme: Light. Switch to Auto (follows the system)"],
  ] as const)("says the %s state in words and toggles", async (theme: Theme, name) => {
    const onToggle = vi.fn<() => void>();
    const { container } = render(<ThemeToggle onToggle={onToggle} theme={theme} />);
    fireEvent.click(screen.getByRole("button", { name }));
    expect(onToggle).toHaveBeenCalledTimes(1);
    expect(await violationsIn(container)).toStrictEqual([]);
  });
});

describe("the app header", () => {
  it("marks the active section and shows the target", async () => {
    const { container } = render(
      <AppHeader active="events" onToggleTheme={vi.fn<() => void>()} target="a1b2c3d" theme="auto" />,
    );
    expect(screen.getByRole("link", { current: "page" }).textContent).toBe("Events");
    expect(screen.getByRole("banner").textContent).toContain("target a1b2c3d");
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("discloses the navigation from the narrow Menu", async () => {
    const { container } = render(
      <AppHeader active="overview" onToggleTheme={vi.fn<() => void>()} target={undefined} theme="dark" />,
    );
    const menu = screen.getByRole("button", { name: "Menu" });
    expect(menu.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(menu);
    expect(menu.getAttribute("aria-expanded")).toBe("true");
    expect(screen.queryByText(targetText)).toBeNull();
    expect(await violationsIn(container)).toStrictEqual([]);
  });
});
