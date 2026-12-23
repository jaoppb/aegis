// The served pages' links stay inside their row, their panel and the page (#381).
import { expect, test as it, type Locator, type Page } from "@playwright/test";
import { stubController, tailnet } from "./answers.ts";

const host = "/hosts/jao-server";
const directory = "hosts/jao-server/monitoring";
const vault = /hosts\/jao-server\/vaultwarden at .* in a new tab/u;
const monitoring = /hosts\/jao-server\/monitoring at monitoring/u;

const open = async (page: Page, path: string): Promise<void> => {
  await stubController(page);
  await page.goto(path);
};

/** How far `inner` passes `outer` on the left or the right, in pixels. */
const overhang = async (inner: Locator, outer: Locator): Promise<number> => {
  const [child, parent] = await Promise.all([inner.boundingBox(), outer.boundingBox()]);
  if (child === null || parent === null) {
    throw new Error("not rendered");
  }
  return Math.max(child.x + child.width - (parent.x + parent.width), parent.x - child.x, 0);
};

const scrolled = async (page: Page): Promise<number> =>
  await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);

/** The bordered row around `inner`. */
const rowOf = (inner: Locator): Locator => inner.locator("xpath=ancestor::div[contains(@class,'rounded-md')][1]");

const expectWithinRow = async (control: Locator): Promise<void> => {
  await expect(control).toBeVisible();
  expect(await overhang(control, rowOf(control))).toBe(0);
};

const expectWithinViewport = async (page: Page, box: Locator): Promise<void> => {
  const found = await box.boundingBox();
  const width = page.viewportSize()?.width ?? 0;
  expect(found?.x).toBeGreaterThanOrEqual(0);
  expect((found?.x ?? 0) + (found?.width ?? 0)).toBeLessThanOrEqual(width);
};

const expectWithinItem = async (link: Locator): Promise<void> => {
  await expect(link).toContainText(tailnet);
  expect(await overhang(link, link.locator("xpath=ancestor::li[1]"))).toBe(0);
};

it.describe("the served pages", () => {
  it("keeps the Open control inside its row", async ({ page }) => {
    await open(page, host);
    await expectWithinRow(page.getByRole("link", { name: vault }));
    await expectWithinRow(page.getByRole("button", { name: `Open ${directory}` }));
    expect(await scrolled(page)).toBeLessThanOrEqual(0);
  });

  it("keeps the open links panel inside the viewport", async ({ page }) => {
    await open(page, host);
    await page.getByRole("button", { name: `Open ${directory}` }).click();
    const panel = page.getByRole("list").filter({ has: page.getByRole("link", { name: monitoring }) });
    await expect(panel.getByRole("link")).toHaveCount(2);
    await expectWithinViewport(page, panel);
    expect(await scrolled(page)).toBeLessThanOrEqual(0);
  });

  it("closes the links panel on Escape and returns the focus", async ({ page }) => {
    await open(page, host);
    const button = page.getByRole("button", { name: `Open ${directory}` });
    await button.click();
    await page.keyboard.press("Escape");
    await expect(page.getByRole("link", { name: monitoring })).toHaveCount(0);
    await expect(button).toBeFocused();
  });

  it("keeps the Served at addresses inside the page", async ({ page }) => {
    await open(page, `${host}/stacks/monitoring`);
    const links = page.getByRole("list", { name: "Served at" }).getByRole("link");
    await expect(links).toHaveCount(2);
    const found = await links.all();
    await Promise.all(found.map(expectWithinItem));
    expect(await scrolled(page)).toBeLessThanOrEqual(0);
  });
});
