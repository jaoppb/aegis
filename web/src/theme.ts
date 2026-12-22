// The theme the reader picked with the theme toggle: "auto" follows the system
// (prefers-color-scheme), "dark" and "light" set data-theme on <html> and are saved in localStorage.

type Theme = "auto" | "dark" | "light";

/** The localStorage key of the saved theme. */
const storageKey = "aegis-theme";

/** The theme a click on the toggle moves to: auto, then dark, then light, then auto again. */
const nextTheme: Readonly<Record<Theme, Theme>> = { auto: "dark", dark: "light", light: "auto" };

const isTheme = (value: string | null): value is Theme => value === "auto" || value === "dark" || value === "light";

/** The saved theme, or auto when none (or an unknown value) is saved. */
const savedTheme = (storage: Storage): Theme => {
  const saved = storage.getItem(storageKey);
  if (isTheme(saved)) {
    return saved;
  }
  return "auto";
};

/** Show `theme` on `root` and save it: auto removes data-theme and the saved value. */
const applyTheme = (theme: Theme, root: HTMLElement, storage: Storage): void => {
  if (theme === "auto") {
    root.removeAttribute("data-theme");
    storage.removeItem(storageKey);
    return;
  }
  root.setAttribute("data-theme", theme);
  storage.setItem(storageKey, theme);
};

export type { Theme };
export { applyTheme, nextTheme, savedTheme, storageKey };
