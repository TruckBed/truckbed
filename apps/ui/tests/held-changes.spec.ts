import { expect, type Page } from "@playwright/test";
import { adminApi, createUser, expectSignedIn, PASSWORD } from "./accounts";
import { signIn } from "./fixtures";
import { hold } from "./hold";
import { test } from "./test";
import { unique } from "./unique";
import { settled } from "./wait";

/**
 * An action interrupted by a session that ended (DESIGN.md §17): it is kept while the viewer signs in
 * again, and carried on for the account that made it, never for another one. The rules for each kind
 * of request: held-changes-logic.spec.ts.
 */

const signInButton = (page: Page) => page.getByRole("button", { name: "Sign in", exact: true });

test("a change made after the session ended is made once its account signs in again, and never for another one", async ({ page }, info) => {
  const admin = await adminApi();
  const [sam, riley] = [unique(info, "held-sam"), unique(info, "held-riley")];
  for (const name of [sam, riley]) await createUser(admin, name);
  const users = (await (await admin.get("/api/v1/users")).json()) as { id: number; username: string }[];
  const samId = users.find((u) => u.username === sam)!.id;
  /** The answers to the page's marks, in order: the title's address and the status. */
  const marks: string[] = [];
  page.on("response", (r) => {
    const title = /^\/api\/v1(\/items\/\d+)\/played$/.exec(new URL(r.url()).pathname)?.[1];
    if (title) marks.push(`${title} ${r.ok() ? "done" : r.status()}`);
  });
  const played = async (title: string) => {
    const res = await page.request.get(`/api/v1${title}`);
    expect(res.status(), title).toBe(200);
    return ((await res.json()) as { userData: { played: boolean } }).userData.played;
  };

  await signIn(page, sam, PASSWORD);
  const libraries = (await (await page.request.get("/api/v1/libraries")).json()) as { id: number; name: string }[];
  await page.goto(`/library/${libraries.find((l) => l.name === "Catalog")!.id}`);
  const cards = page.locator("main a[href^='/item/'][aria-keyshortcuts]");
  await expect(cards.first()).toBeVisible();
  // A new document would be without it.
  await page.evaluate(() => document.documentElement.setAttribute("data-same-document", ""));
  const titles = (await cards.evaluateAll((links) => links.map((a) => a.getAttribute("href")!.replace("/item/", "/items/")))).slice(0, 4);
  const mark = async (title: string) => {
    await page.locator(`main a[href='${title.replace("/items/", "/item/")}'][aria-keyshortcuts]`).focus();
    await page.keyboard.press("w");
  };
  /** Ends Sam's session on the server. The page marks two titles watched before it hears of that, and then asks to sign in. */
  const markTooLate = async (first: string, second: string) => {
    await expectSignedIn(page);
    await settled(page);
    const me = await hold(page, "**/api/v1/auth/me");
    expect((await admin.delete(`/api/v1/users/${samId}/sessions`)).ok(), "end the session").toBe(true);
    await mark(first);
    await mark(second);
    await expect.poll(() => marks).toContain(`${first} 401`);
    me.release((route) => route.continue());
    await expect(signInButton(page)).toBeVisible();
  };
  const signInHere = async (name: string) => {
    await page.getByLabel("Username or email").fill(name);
    await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
    await signInButton(page).click();
    await expectSignedIn(page);
  };
  const toasts = page.getByRole("region", { name: /^Notifications/ }).getByRole("listitem");
  const [a, b, c, d] = titles as [string, string, string, string];

  await markTooLate(a, b);
  await signInHere(sam);
  await expect(toasts.filter({ hasText: /^Marked .* watched/ })).toHaveCount(2);
  expect(marks, "each made once, in order").toEqual([`${a} 401`, `${a} done`, `${b} done`]);
  expect([await played(a), await played(b)]).toEqual([true, true]);

  marks.length = 0;
  await markTooLate(c, d);
  await signInHere(riley);
  await expect(toasts.filter({ hasText: "You've been signed out." })).toHaveCount(1);
  // Riley's own mark, made after whatever would have been sent.
  await mark(c);
  await expect.poll(() => marks).toContain(`${c} done`);
  await settled(page);
  expect(marks, "only what Riley did").toEqual([`${c} 401`, `${c} done`]);
  expect(await played(d), "for Riley").toBe(false);
  await signIn(page, sam, PASSWORD);
  expect([await played(c), await played(d)], "for Sam").toEqual([false, false]);
  await expect(page.locator("html"), "signing in didn't load the page again").toHaveAttribute("data-same-document");
  await admin.dispose();
});
