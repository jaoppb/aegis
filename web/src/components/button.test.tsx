import { fireEvent, render, screen } from "@testing-library/preact";
import { describe, expect, it, vi } from "vitest";
import { violationsIn } from "../test-axe.ts";
import { Button } from "./button.tsx";
import type { ButtonVariant } from "./types.ts";

const variants: readonly ButtonVariant[] = ["primary", "secondary", "ghost"];

describe("the button", () => {
  it.each(variants)("is a %s button that answers a click", async (variant) => {
    const onClick = vi.fn<() => void>();
    const { container } = render(
      <Button onClick={onClick} variant={variant}>
        Sync
      </Button>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Sync" }));
    expect(onClick).toHaveBeenCalledTimes(1);
    expect(await violationsIn(container)).toStrictEqual([]);
  });

  it("ignores a click while busy", async () => {
    const onClick = vi.fn<() => void>();
    const { container } = render(
      <Button busy={true} onClick={onClick} variant="primary">
        Syncing
      </Button>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Syncing" }));
    expect(onClick).not.toHaveBeenCalled();
    expect(await violationsIn(container)).toStrictEqual([]);
  });
});
