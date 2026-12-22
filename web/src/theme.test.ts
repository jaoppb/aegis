import { describe, expect, it } from "vitest";
import { applyTheme, nextTheme, savedTheme, storageKey } from "./theme.ts";

describe("the theme", () => {
  it("moves auto, dark, light and back to auto", () => {
    expect([nextTheme.auto, nextTheme.dark, nextTheme.light]).toStrictEqual(["dark", "light", "auto"]);
  });

  it("is auto when nothing or something unknown is saved", () => {
    localStorage.clear();
    expect(savedTheme(localStorage)).toBe("auto");
    localStorage.setItem(storageKey, "sepia");
    expect(savedTheme(localStorage)).toBe("auto");
  });

  it("saves dark and light on the root and forgets them for auto", () => {
    const root = document.createElement("html");
    applyTheme("light", root, localStorage);
    expect(root.getAttribute("data-theme")).toBe("light");
    expect(savedTheme(localStorage)).toBe("light");
    applyTheme("auto", root, localStorage);
    expect(root.hasAttribute("data-theme")).toBe(false);
    expect(localStorage.getItem(storageKey)).toBeNull();
  });
});
