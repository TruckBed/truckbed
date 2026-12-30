import type { ItemSummary } from "@truckbed/api-client";
import { expect } from "@playwright/test";
import { signIn } from "./fixtures";
import { test } from "./test";
import { opened, settled } from "./wait";

/**
 * Where focus goes when a dialog closes and what opened it is gone (DESIGN.md §6.7, §12.4): to its
 * neighbor, wherever the page has moved that meanwhile. The titles are the server's; which of them
 * a row has is up to the test.
 */

test("a card that went while the command palette was open over it gives the focus to the one beside it", async ({ page }) => {
  await signIn(page);
  let started: ItemSummary[] = [];
  const taken = new Set<string>();
  await page.route("**/api/v1/items/resume*", (route) => route.fulfill({ json: started }));
  await page.route("**/api/v1/items/latest?*", async (route) => {
    const items = (await (await route.fetch()).json()) as ItemSummary[];
    await route.fulfill({ json: items.filter((item) => !taken.has(`/item/${item.id}`)) });
  });
  await page.goto("/");
  const row = page.locator("main section[aria-label='Recently added in Movies']");
  const cards = row.locator("a[href^='/item/'][title]");
  await expect(cards.first()).toBeVisible();
  await settled(page);
  const [, goes, beside] = await cards.evaluateAll((links) => links.map((a) => a.getAttribute("href")!));
  const card = (href: string) => row.locator(`a[href='${href}'][title]`);
  await card(goes!).focus();
  await page.keyboard.press("Control+k");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await opened(palette);

  // The viewer comes back to the tab, which asks again: a row has come above all others, and the card has gone.
  const [title] = (await (await page.request.get("/api/v1/items/latest?limit=1&libraryId=1")).json()) as ItemSummary[];
  started = [{ ...title!, userData: { ...title!.userData, positionMs: 5000, played: false } }];
  taken.add(goes!);
  await page.clock.setSystemTime(Date.now() + 10 * 60_000);
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange", { bubbles: true })));
  await expect(page.locator("main section[aria-label='Continue watching']")).toBeAttached();
  await expect(card(goes!)).toHaveCount(0);
  await settled(page);

  await page.keyboard.press("Escape");
  await expect(palette).toHaveCount(0);
  await expect(card(beside!)).toBeFocused();
});
