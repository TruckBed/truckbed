import { expect, type Page } from "@playwright/test";
import { signIn } from "./fixtures";
import { test } from "./test";
import { settled } from "./wait";

/**
 * Code that loads later and can't be had for a while (DESIGN.md §9): it is asked for again when it is
 * next needed, without a reload. (What shows meanwhile: recovery.spec.ts.) The files are taken away
 * in the browser; the server isn't changed.
 */

/** The file of module `name` can't be had until `restore`. Each lazy module is a file named after it; `asked` counts the requests. */
async function chunkGone(page: Page, name: string) {
  const files = `**/assets/${name}-*.js`;
  const gone = { asked: 0, restore: () => page.unroute(files) };
  await page.route(files, (route) => {
    gone.asked++;
    return route.fulfill({ status: 404, contentType: "text/plain", body: "Not found" });
  });
  return gone;
}

test("a page and a piece of the shell whose code couldn't be loaded are there the next time a page is opened", async ({ page }) => {
  await signIn(page);
  const toasts = await chunkGone(page, "Toast");
  await page.goto("/libraries");
  await expect(page.getByRole("main").getByRole("heading", { level: 1, name: "Libraries" })).toBeVisible();
  await expect.poll(() => toasts.asked).toBeGreaterThan(0);
  await settled(page);
  await expect(page.getByRole("region", { name: /^Notifications/ })).toHaveCount(0);
  // A new document would be without it.
  await page.evaluate(() => document.documentElement.setAttribute("data-same-document", ""));
  const nav = page.getByRole("navigation", { name: "Main" });
  const search = await chunkGone(page, "Search");
  await nav.getByRole("link", { name: "Search" }).click();
  await expect(page.getByRole("alert").filter({ hasText: "TruckBed needs a reload" })).toBeVisible();
  expect(search.asked).toBeGreaterThan(0);

  await search.restore();
  await toasts.restore();
  await nav.getByRole("link", { name: "Home", exact: true }).click();
  await expect(page.getByRole("heading", { name: /Recently added/ }).first()).toBeVisible();
  await expect(page.getByRole("region", { name: /^Notifications/ }), "the toasts").toBeAttached();
  await nav.getByRole("link", { name: "Search" }).click();
  await expect(page.getByRole("main").getByRole("searchbox")).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("data-same-document");
});
