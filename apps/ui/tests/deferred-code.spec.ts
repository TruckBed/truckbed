import { expect, type Locator, type Page } from "@playwright/test";
import { signIn } from "./fixtures";
import { refuse } from "./hold";
import { test } from "./test";
import { settled } from "./wait";

/**
 * Code that loads later and can't be had for a while (DESIGN.md §9): it is asked for again when it is
 * next needed, without a reload, and what the viewer asked for says meanwhile that it is missing.
 * (What shows in place of a page or a piece of the shell: recovery.spec.ts.) The files are taken away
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

test("what the viewer asked for says in a toast that its code couldn't be loaded, the page stays, and asking again brings it", async ({ page }) => {
  /** On the page that shows: asks for a piece, by the name of its module, while its code is gone, and again once it is back, when `comes` does. */
  const missing = async (piece: string, ask: () => Promise<void>, comes: Locator) => {
    await settled(page);
    await page.getByRole("heading", { level: 1 }).evaluate((el) => el.setAttribute("data-same-page", ""));
    const samePage = page.locator("h1[data-same-page]");
    const gone = await chunkGone(page, piece);
    await ask();
    const toast = page.getByRole("region", { name: /^Notifications/ }).getByRole("listitem").filter({ hasText: "TruckBed needs a reload" });
    await expect(toast.getByRole("button", { name: "Reload" }), piece).toBeVisible();
    expect(gone.asked, piece).toBeGreaterThan(0);
    await expect(samePage, piece).toBeAttached();
    await expect(page.getByRole("alert").filter({ hasText: /\S/ }), piece).toHaveCount(0);
    await toast.getByRole("button", { name: "Dismiss" }).click();
    await expect(toast).toHaveCount(0);

    await gone.restore();
    await ask();
    await expect(comes, piece).toBeVisible();
    await expect(samePage, piece).toBeAttached();
  };
  const press = (name: string) => () => page.getByRole("button", { name }).click();

  // Signed out. The answer to the passkey's start is the test's, so no browser prompt opens.
  await page.route("**/api/v1/auth/passkey/start", refuse(404, "no_passkeys", "none"));
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Sign in with a passkey" })).toBeVisible();
  await missing("webauthn", press("Sign in with a passkey"), page.getByText("None of your passkeys work on this address."));

  await signIn(page);
  await page.goto("/settings/profile");
  await expect(page.getByRole("button", { name: "Change password" })).toBeVisible();
  await missing("ChangePasswordDialog", press("Change password"), page.getByRole("dialog", { name: "Change password" }));

  const libraries = (await (await page.request.get("/api/v1/libraries")).json()) as { id: number; name: string }[];
  await page.goto(`/library/${libraries.find((l) => l.name === "Catalog")!.id}`);
  const card = page.locator("main a[href^='/item/'][aria-keyshortcuts]").first();
  await expect(card).toBeVisible();
  const select = async () => {
    await card.focus();
    await page.keyboard.press("x");
  };
  await missing("BulkBar", select, page.getByRole("region", { name: "Selection" }));
  await missing("FilterBuilder", press("More filters"), page.getByRole("region", { name: "More filters" }));
  await missing("SmartViewDialog", press("Save view"), page.getByRole("dialog", { name: "Save this view" }));
});
