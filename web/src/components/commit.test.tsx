import { act, fireEvent, render, screen } from "@testing-library/preact";
import { describe, expect, it, vi } from "vitest";
import { violationsIn } from "../test-axe.ts";
import { Commit } from "./commit.tsx";

const tens = 4;
const id = "a1b2c3d4e5".repeat(tens);
const shownFor = 2000;

const stubClipboard = (writeText: (text: string) => Promise<void>): void => {
  vi.stubGlobal("navigator", { clipboard: { writeText } });
};

/** What the live region of the button says. */
const announced = (): string => document.querySelector("[aria-live]")?.textContent ?? "";

const press = async (): Promise<void> => {
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Copy commit id" }));
    await Promise.resolve();
  });
};

/** Let `time` pass on the fake clock, then give back the real clock and globals. */
const pass = async (time: number): Promise<void> => {
  await act(() => {
    vi.advanceTimersByTime(time);
  });
  vi.useRealTimers();
  vi.unstubAllGlobals();
};

describe("a commit", () => {
  it("keeps the full id as text and title, cut by CSS only", async () => {
    const { container } = render(<Commit id={id} />);
    const text = screen.getByTitle(id);
    expect(text.textContent).toBe(id);
    expect(text.className).toContain("truncate");
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("copies the full id and says so for a moment", async () => {
    vi.useFakeTimers();
    const writeText = vi.fn<(text: string) => Promise<void>>().mockResolvedValue(undefined);
    stubClipboard(writeText);
    render(<Commit id={id} />);
    await press();
    expect(writeText).toHaveBeenCalledWith(id);
    expect(announced()).toBe("Copied");
    await pass(shownFor);
    expect(announced()).toBe("");
  });

  it("says when the clipboard refuses", async () => {
    stubClipboard(vi.fn<(text: string) => Promise<void>>().mockRejectedValue(new Error("denied")));
    render(<Commit id={id} />);
    await press();
    expect(announced()).toBe("Copy failed");
    vi.unstubAllGlobals();
  });
});
