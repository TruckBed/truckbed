import { expect } from "@playwright/test";
import { DEMO_SHOTS, fakeVisitor, OWN_PAGES, SERVER_PAGES } from "./demo";
import { isPhone, noAccess, row, serverNav } from "./roles";
import { test } from "./test";
import { idle, opened, settled } from "./wait";

/**
 * What a demo's visitor sees, at every size (DESIGN.md §2.4): the pages the server answers them and
 * none it doesn't, with every control on them. The visitor is a fake (demo.ts), held against the
 * server's own answers by demo.alone.spec.ts.
 */

test("a visitor's settings: no profile and no security page, and a way to sign out at every size", async ({ page }, info) => {
  await fakeVisitor(page);
  await page.goto("/settings");
  const pages = page.getByRole("navigation", { name: "My settings pages" });
  await expect(pages.getByRole("link")).toHaveText(OWN_PAGES);
  for (const own of ["profile", "security"]) {
    await page.goto(`/settings/${own}`);
    await expect(noAccess(page), own).toBeVisible();
  }
  await page.goto("/settings?q=password");
  await expect(page.getByText("No settings match", { exact: false })).toBeVisible();
  if (isPhone(page)) {
    await page.goto("/settings");
    await expect(page.getByRole("main").getByRole("button", { name: "Sign out" })).toBeVisible();
    await settled(page);
    await page.screenshot({ path: `${DEMO_SHOTS}/account-${info.project.name}.png` });
    return;
  }
  await page.goto("/");
  await page.getByRole("button", { name: /^Account: / }).click();
  const menu = page.getByRole("menu");
  await opened(menu);
  await expect(menu.getByRole("menuitem")).toHaveText(["My settings", "Server settings", "Activity", "Sign out"]);
  await page.screenshot({ path: `${DEMO_SHOTS}/account-${info.project.name}.png` });
});

test("a visitor's Server pages: every one that answers them, and none that doesn't", async ({ page }) => {
  const { asked } = await fakeVisitor(page);
  await page.goto("/admin");
  await expect(serverNav(page).getByRole("link")).toHaveText(SERVER_PAGES);
  for (const gone of ["logs", "notifications"]) {
    await page.goto(`/admin/${gone}`);
    await expect(noAccess(page), gone).toBeVisible();
  }
  // Every page with its controls, and no error where a read was refused.
  const pages: { path: string; control: string }[] = [
    { path: "/admin/users", control: "Add user" },
    { path: "/admin/roles", control: "Add role" },
    { path: "/admin/libraries", control: "Add library" },
    { path: "/admin/plugins", control: "Install plugin" },
    { path: "/admin/activity", control: "Message everyone watching" },
    { path: "/admin/activity", control: "Scan all" },
  ];
  for (const { path, control } of pages) {
    await page.goto(path);
    await expect(page.getByRole("main").getByRole("button", { name: control, exact: true }), `${path}: ${control}`).toBeVisible();
    await settled(page);
    await expect(page.getByRole("alert").filter({ hasText: /\S/ }), path).toHaveCount(0);
  }
  await page.goto("/admin/statistics");
  await expect(page.getByRole("heading", { name: "Most played" })).toBeVisible();
  await expect(page.getByRole("table", { name: "Users" })).toBeVisible();
  await idle(page);
  expect(asked, "hidden reads that went out").toEqual([]);
});

test("a visitor's palette lists the same pages, and nothing the server doesn't answer", async ({ page }) => {
  await fakeVisitor(page);
  await page.goto("/libraries");
  await expect(page.getByRole("main").getByRole("heading", { level: 1 })).toBeVisible();
  await page.locator("main#main").focus();
  await page.keyboard.press("Control+k");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await opened(palette);
  const found = async (query: string, name: RegExp) => {
    await palette.getByRole("combobox").fill(query);
    await expect(palette.getByRole("option", { name }).first(), query).toBeVisible();
  };
  const missing = async (query: string, name: RegExp) => {
    await palette.getByRole("combobox").fill(query);
    // Something else is still found, or the palette says that nothing is.
    await expect(palette.getByRole("option").first().or(palette.getByText(/^Nothing matches/)), query).toBeVisible();
    await expect(palette.getByRole("option", { name }), query).toHaveCount(0);
  };
  await found("users", /^Users/);
  await found("roles", /^Roles/);
  await found("statistics", /^Statistics/);
  await found("most played", /^Most played/);
  await found("activity", /^Activity/);
  await found("sign out", /^Sign out/);
  await missing("logs", /^(Logs|Server log)/);
  await missing("security", /^Security/);
  await missing("passkeys", /^Passkeys/);
  await missing("change password", /^Change password/);
  await missing("profile", /^Profile/);
});

test("accounts as a visitor sees them: no address, nothing about how they sign in, and only their own opens", async ({ page }) => {
  const { asked, visitor } = await fakeVisitor(page);
  await page.goto("/admin/users");
  await expect(row(page, "Visitor").getByText("You", { exact: true })).toBeVisible();
  await expect(page.getByRole("main")).not.toContainText("Two-step sign-in");
  await expect(page.getByRole("main")).not.toContainText("can do more than yours");
  // Every row keeps its controls: what they would change, the server refuses.
  for (const edit of await page.getByRole("main").getByRole("button", { name: "Edit", exact: true }).all()) await expect(edit).toBeEnabled();
  // Statistics of an account: the visitor's own open, nobody else's do, by the list or by address.
  await page.route(/\/api\/v1\/statistics\/users/, (route) =>
    route.fulfill({
      json: {
        days: null,
        users: [
          { userId: visitor.id, username: visitor.username, displayName: "Visitor", plays: 1, playedMs: 60_000, lastPlayedAt: null },
          { userId: visitor.id + 1000, username: "sam", displayName: "Sam", plays: 2, playedMs: 120_000, lastPlayedAt: null },
        ],
      },
    }),
  );
  await page.goto("/admin/statistics");
  const totals = page.getByRole("table", { name: "Users" });
  await expect(totals.getByText("Sam", { exact: true })).toBeVisible();
  await expect(totals.getByRole("link")).toHaveCount(1);
  await expect(totals.getByRole("link")).toHaveAttribute("href", new RegExp(`/admin/statistics/${visitor.id}(\\?|$)`));
  await page.goto(`/admin/statistics/${visitor.id + 1000}`);
  await expect(noAccess(page)).toBeVisible();
  await page.goto(`/admin/statistics/${visitor.id}`);
  await expect(page.getByRole("heading", { level: 1, name: "Visitor" })).toBeVisible();
  await settled(page);
  expect(asked, "hidden reads that went out").toEqual([]);
});

test("what only a plugin, the server's folders or a metadata search would answer is left out", async ({ page }) => {
  const { asked } = await fakeVisitor(page);
  await page.route("**/api/v1/ui/extensions", (route) =>
    route.fulfill({
      json: {
        plugins: [
          { id: "fake", name: "Fake", slots: [{ slot: "search_results", title: "From the plugin", route: "/search" }], pages: [{ id: "main", title: "Fake page", route: "/page" }], scripts: [{ route: "/a.js" }], imageHosts: [] },
        ],
      },
    }),
  );
  await page.goto("/search?q=pattern");
  await expect(page.locator("main a[href^='/item/']").first()).toBeVisible();
  await settled(page);
  await expect(page.getByRole("region", { name: "From the plugin" })).toHaveCount(0);
  await page.goto("/libraries");
  await expect(page.locator("main a[href^='/library/']").first()).toBeVisible();
  await expect(page.getByRole("link", { name: "Fake page" })).toHaveCount(0);
  await page.goto("/plugin/fake/main");
  await expect(noAccess(page)).toBeVisible();

  // A library's folders are typed: the button that lists the server's own is left out.
  await page.goto("/admin/libraries");
  await page.getByRole("button", { name: "Add library" }).click();
  const dialog = page.getByRole("dialog", { name: "Add library" });
  await opened(dialog);
  await expect(dialog.getByRole("textbox", { name: "Folder 1" })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Browse" })).toHaveCount(0);

  // A title's details keep Refresh metadata, and have no Fix match.
  const search = await page.request.get("/api/v1/search?q=Test%20Pattern%20One&limit=5");
  expect(search.status(), "search").toBe(200);
  const movie = ((await search.json()) as { id: number; title: string }[]).find((i) => i.title === "Test Pattern One");
  expect(movie, "sample movie (dev/scripts/gen-media.sh)").toBeTruthy();
  await page.goto(`/item/${movie!.id}`);
  const details = page.getByRole("button", { name: "Technical details" });
  await expect(details).toHaveAttribute("aria-expanded", "false");
  await details.click();
  await expect(page.getByRole("button", { name: "Refresh metadata" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Fix match" })).toHaveCount(0);
  await page.getByRole("main").getByRole("button", { name: "More actions", exact: true }).click();
  await expect(page.getByText("Refresh metadata", { exact: true }).last()).toBeVisible();
  await expect(page.getByRole("menuitem", { name: /Fix match/ })).toHaveCount(0);
  await expect(page.getByText(/^Fix match/)).toHaveCount(0);
  await idle(page);
  expect(asked, "hidden reads that went out").toEqual([]);
});
