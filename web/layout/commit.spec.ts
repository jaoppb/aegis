// The commit stays inside its box and no screen scrolls sideways (#380).
import { expect, test as it, type Locator, type Page } from "@playwright/test";
import { stubController, target } from "./answers.ts";

const stackPath = "/hosts/jao-server/stacks/vaultwarden";
const screens = [
  ["Overview", "/"],
  ["Host", "/hosts/jao-server"],
  ["Stack", stackPath],
  ["Events", "/events"],
  ["Sync", "/sync"],
] as const;
/** A header of one row is at most this tall: 56px from tablet up, 60px on a phone. */
const rowHeight = 64;

/** How far the right edge of `inner` passes the right edge of `outer`, in pixels. */
const overhang = async (inner: Locator, outer: Locator): Promise<number> => {
  const [child, parent] = await Promise.all([inner.boundingBox(), outer.boundingBox()]);
  if (child === null || parent === null) {
    throw new Error("not rendered");
  }
  return Math.max(child.x + child.width - (parent.x + parent.width), parent.x - child.x, 0);
};

const commitIn = (box: Locator): Locator => box.getByTitle(target);

const tileOf = (page: Page): Locator =>
  page.getByRole("main").getByText("Target commit", { exact: true }).locator("..");

const open = async (page: Page, path: string): Promise<void> => {
  await stubController(page);
  await page.goto(path);
};

it.describe("the screens", () => {
  for (const [name, path] of screens) {
    it(`the ${name} screen does not scroll sideways`, async ({ page }) => {
      await open(page, path);
      await expect(page.getByRole("banner").getByTitle(target)).toBeVisible();
      await page.waitForLoadState("networkidle");
      const wider = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
      expect(wider).toBeLessThanOrEqual(0);
    });
  }
});

it.describe("the target commit", () => {
  it("stays in a header of one row, with its button", async ({ page }) => {
    await open(page, "/");
    const header = page.getByRole("banner");
    await expect(commitIn(header)).toBeVisible();
    expect((await header.boundingBox())?.height).toBeLessThanOrEqual(rowHeight);
    expect(await overhang(commitIn(header), header)).toBe(0);
    expect(await overhang(header.getByRole("button", { name: "Copy commit id" }), header)).toBe(0);
  });

  for (const path of ["/", stackPath]) {
    it(`stays in the tile of ${path}, which copies the full id`, async ({ page }) => {
      await open(page, path);
      const tile = tileOf(page);
      await expect(commitIn(tile)).toBeVisible();
      expect(await overhang(commitIn(tile), tile)).toBe(0);
      const button = tile.getByRole("button", { name: "Copy commit id" });
      expect(await overhang(button, tile)).toBe(0);
      await button.click();
      await expect(tile.getByText("Copied")).toBeAttached();
      expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(target);
    });
  }
});
