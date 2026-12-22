import { fireEvent, render, screen } from "@testing-library/preact";
import { describe, expect, it } from "vitest";
import { App } from "./app.tsx";
import { violationsIn } from "./test-axe.ts";
import { storageKey } from "./theme.ts";

const autoTheme = /^Theme: Auto/u;
const darkTheme = /^Theme: Dark/u;
const lightTheme = /^Theme: Light/u;

describe("the dashboard", () => {
  it("says it is in progress and points to aegis status", () => {
    render(<App />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Dashboard in progress");
    expect(screen.getByText("aegis status").tagName).toBe("CODE");
  });

  it("cycles the theme from the header and saves it", () => {
    localStorage.clear();
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: autoTheme }));
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    expect(localStorage.getItem(storageKey)).toBe("dark");
    fireEvent.click(screen.getByRole("button", { name: darkTheme }));
    fireEvent.click(screen.getByRole("button", { name: lightTheme }));
    expect(document.documentElement.hasAttribute("data-theme")).toBe(false);
    expect(localStorage.getItem(storageKey)).toBeNull();
  });

  it("has no accessibility violations", async () => {
    const { container } = render(<App />);
    expect(await violationsIn(container)).toStrictEqual([]);
  });
});
