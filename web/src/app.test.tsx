import { render, screen } from "@testing-library/preact";
import { describe, expect, it } from "vitest";
import { axe } from "vitest-axe";
import { App } from "./app.tsx";

describe("the dashboard", () => {
  it("says it is in progress and points to aegis status", () => {
    render(<App />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Dashboard in progress");
    expect(screen.getByText("aegis status").tagName).toBe("CODE");
  });

  it("has no accessibility violations", async () => {
    const { container } = render(<App />);
    const { violations } = await axe(container);
    expect(violations).toStrictEqual([]);
  });
});
