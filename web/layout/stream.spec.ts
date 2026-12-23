// The Overview says how current it is without overflowing, at every width (#356).
import { expect, test as it, type Page } from "@playwright/test";
import { stubController } from "./answers.ts";

const reconnecting = /^reconnecting, last update/u;

const scrolled = async (page: Page): Promise<number> =>
  await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);

const expectWithinViewport = async (page: Page, words: string | RegExp): Promise<void> => {
  const found = await page.getByText(words, { exact: true }).boundingBox();
  const width = page.viewportSize()?.width ?? 0;
  expect(found?.x).toBeGreaterThanOrEqual(0);
  expect((found?.x ?? 0) + (found?.width ?? 0)).toBeLessThanOrEqual(width);
  expect(await scrolled(page)).toBeLessThanOrEqual(0);
};

it.describe("the overview's stream state", () => {
  it("shows live inside the page", async ({ page }) => {
    await stubController(page);
    await page.goto("/");
    await expect(page.getByText("live", { exact: true })).toBeVisible();
    await expectWithinViewport(page, "live");
  });

  it("shows reconnecting and its banner inside the page", async ({ page }) => {
    await stubController(page, { ends: true });
    await page.goto("/");
    await expect(page.getByText(reconnecting)).toBeVisible();
    await expect(page.getByRole("alert")).toBeVisible();
    await expectWithinViewport(page, reconnecting);
  });
});
