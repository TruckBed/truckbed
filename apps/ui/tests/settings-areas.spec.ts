import { expect, type Locator, type Page } from "@playwright/test";
import type { SettingsArea } from "../src/lib/session";
import { audit, signIn } from "./fixtures";
import { Admin, forbidden, noAccess, openAccountPlaces, place, serverNav, unique } from "./roles";
import { CASES, FINDS, holdsArea, PAGE_IDS, type PageId, PAGES } from "./settings-areas";
import { test } from "./test";
import { idle, settled } from "./wait";

/**
 * Settings areas (DESIGN.md §2.4, §11): what an account sees of the Server area for the areas its
 * role holds, against the real server. Each role case makes a role and an account in it, and looks
 * at the way in, the page list, the settings search, the command palette, and every Server page
 * opened by its address. What isn't shown must say so instead of trying: the server refuses none
 * of the requests a page makes. No setting is saved. Which pages every other set of areas opens is
 * in settings-areas-logic.spec.ts.
 */

/** The command palette, open and with everything it lists loaded. */
async function openPalette(page: Page): Promise<Locator> {
  await settled(page);
  await page.keyboard.press("Control+k");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await expect(palette.getByRole("combobox")).toBeFocused();
  await settled(page);
  return palette;
}
/** Options with exactly this label, and `hint` in the line under it. */
const option = (page: Page, palette: Locator, label: string, hint: string) =>
  palette.getByRole("option").filter({ has: page.getByText(label, { exact: true }) }).filter({ hasText: hint });

/** Opens a Server page at its address: it is there, and shows no error. */
async function opensPage(page: Page, id: PageId) {
  await page.goto(`/admin/${id}`);
  await expect(page.getByRole("heading", { level: 1, name: PAGES[id], exact: true }), `/admin/${id}`).toBeVisible();
  await settled(page);
  await expect(page.getByRole("main").getByRole("alert").filter({ hasText: /\S/ }), `an error on /admin/${id}`).toHaveCount(0);
}

for (const { name, areas, permissions = [], pages } of CASES.filter((c) => c.inApp)) {
  test(`${name}: the Server area shows what the role holds, and nothing else`, async ({ page }, info) => {
    test.skip(info.project.name !== "lg", "what the role opens: one tier (a phone's way in has its own test)");
    test.setTimeout(120_000);
    const holds = (area: SettingsArea | "any") => holdsArea(areas, area);
    const admin = await Admin.open();
    try {
      const role = await admin.role({ name: unique(info, "Areas"), permissions: [...permissions], settingsAreas: [...areas] });
      const user = await admin.user(unique(info, "areas"), role.id);
      expect(user.settingsAreas, "the contract's areas, in its order").toEqual([...areas]);
      const refused = forbidden(page);
      const asked: string[] = [];
      page.on("request", (r) => asked.push(new URL(r.url()).pathname));
      await signIn(page, user.username);

      await test.step("the way in, and the page list", async () => {
        const places = await openAccountPlaces(page);
        await expect(place(page, places, "Server settings")).toHaveCount(pages.length > 0 ? 1 : 0);
        await page.goto("/admin");
        if (pages.length === 0) return expect(noAccess(page)).toBeVisible();
        await expect(serverNav(page).getByRole("link")).toHaveText(pages.map((id) => PAGES[id]));
        await expect(page).toHaveURL(new RegExp(`/admin/${pages[0]}$`));
      });

      if (pages.length > 0)
        await test.step("the settings search", async () => {
          const search = page.getByRole("searchbox", { name: "Search Server" });
          for (const { title, query, area, on } of FINDS) {
            await search.fill(query);
            await expect(page.getByRole("heading", { name: `Settings matching “${query}”` })).toBeVisible();
            const found = page.getByRole("main").getByRole("link").filter({ has: page.getByText(title, { exact: true }) });
            await expect(found, `searching for ${title}`).toHaveCount(holds(area) ? 1 : 0);
            if (on && holds(area)) await expect(found, `the page ${title} is on`).toHaveAttribute("href", new RegExp(`^/admin/${on}\\?field=`));
          }
        });

      await test.step("the command palette", async () => {
        await page.goto("/");
        const palette = await openPalette(page);
        const input = palette.getByRole("combobox");
        for (const id of PAGE_IDS) {
          await input.fill(`${PAGES[id]} Server settings`);
          await idle(page);
          await expect(option(page, palette, PAGES[id], "Server settings"), `${PAGES[id]} in the palette`).toHaveCount(pages.includes(id) ? 1 : 0);
        }
        for (const { title, query, area, on } of FINDS) {
          await input.fill(query);
          await idle(page);
          await expect(option(page, palette, title, "Server ›"), `${title} in the palette`).toHaveCount(holds(area) ? 1 : 0);
          if (on && holds(area)) await expect(option(page, palette, title, `Server › ${PAGES[on]}`), `the page the palette names for ${title}`).toHaveCount(1);
        }
        await input.fill("Restart the server");
        await idle(page);
        await expect(palette.getByRole("option", { name: "Restart the server" })).toHaveCount(holds("server") ? 1 : 0);
      });

      await test.step("every page by its address", async () => {
        for (const id of PAGE_IDS) {
          if (pages.includes(id)) await opensPage(page, id);
          else {
            await page.goto(`/admin/${id}`);
            await expect(noAccess(page), `/admin/${id}`).toBeVisible();
          }
        }
      });

      await settled(page);
      expect(refused, "requests the server refused").toEqual([]);
      if (areas.length === 0) expect(asked.filter((path) => /^\/api\/v1\/(settings|system\/(problems|logs|transcoding))/.test(path)), "requests that need an area").toEqual([]);
    } finally {
      await admin.close();
    }
  });
}

/** Signs in as a new account whose role holds just these areas. */
async function signInHolding(admin: Admin, page: Page, base: string, settingsAreas: SettingsArea[], permissions: string[] = []) {
  const role = await admin.role({ name: base, settingsAreas, permissions });
  const user = await admin.user(base.toLowerCase(), role.id);
  await signIn(page, user.username);
  return role;
}

test("a role with one area alone opens its pages, and they ask for nothing the server refuses", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "what the pages ask for: one tier");
  // The areas whose own page no other test opens with a role that holds nothing else.
  const alone = CASES.filter((c) => ["only logs", "only notifications", "only appearance"].includes(c.name));
  expect(alone, "their rows in CASES").toHaveLength(3);
  const admin = await Admin.open();
  try {
    const refused = forbidden(page);
    for (const { name, areas, pages } of alone) {
      await signInHolding(admin, page, unique(info, name.replace(" ", "-")), [...areas]);
      for (const id of pages) await opensPage(page, id);
      expect(refused, `${name}: requests the server refused`).toEqual([]);
    }
  } finally {
    await admin.close();
  }
});

test("on a phone, My settings leads to the Server area's page list, for a role that opens any of it", async ({ page }, info) => {
  test.skip(info.project.name !== "xs", "a phone lists the pages; every other size has the account menu and the sub-nav");
  const admin = await Admin.open();
  try {
    const refused = forbidden(page);
    await signInHolding(admin, page, unique(info, "Watcher"), []);
    await expect(place(page, await openAccountPlaces(page), "Server settings")).toHaveCount(0);
    await page.goto("/admin");
    await expect(noAccess(page)).toBeVisible();

    const roles: { base: string; areas: SettingsArea[]; permissions: string[]; pages: string[] }[] = [
      { base: "Mailer", areas: ["email"], permissions: [], pages: ["Users", "About"] },
      { base: "Librarian", areas: [], permissions: ["manage_libraries"], pages: ["Libraries", "Activity"] },
    ];
    for (const { base, areas, permissions, pages } of roles) {
      await signInHolding(admin, page, unique(info, base), areas, permissions);
      await place(page, await openAccountPlaces(page), "Server settings").click();
      await expect(serverNav(page).getByRole("link")).toHaveText(pages);
      // The list is the area's own page: no page of it opens by itself.
      await settled(page);
      await expect(page).toHaveURL(/\/admin$/);
    }
    expect(refused, "requests the server refused").toEqual([]);
  } finally {
    await admin.close();
  }
});

test("the page the email and sign-in settings share shows the part the account holds", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "which settings a role is shown: one tier");
  const admin = await Admin.open();
  try {
    await signInHolding(admin, page, unique(info, "Mailer"), ["email"]);
    await page.goto("/admin/users");
    await expect(page.getByRole("heading", { name: "Email", exact: true })).toBeVisible();
    await expect(page.getByLabel("Mail server")).toBeVisible();
    await expect(page.getByRole("button", { name: "Send test email" })).toBeVisible();
    await expect(page.getByRole("heading", { name: "Accounts & sign-in" })).toHaveCount(0);
    await expect(page.getByRole("switch", { name: "Anyone can create an account" })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Add user" })).toHaveCount(0);

    await signInHolding(admin, page, unique(info, "Doorman"), ["sign_in"]);
    await page.goto("/admin/users");
    await expect(page.getByRole("heading", { name: "Accounts & sign-in", exact: true })).toBeVisible();
    await expect(page.getByRole("switch", { name: "Anyone can create an account" })).toBeVisible();
    await expect(page.getByLabel("Mail server")).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Send test email" })).toHaveCount(0);
    // The networking page, with the one sign-in setting there and none of the server's.
    await page.goto("/admin/networking");
    await page.getByRole("main").getByRole("button", { name: "Advanced", exact: true }).click();
    await expect(page.getByRole("switch", { name: "HTTPS-only sign-in cookie" })).toBeVisible();
    await expect(page.getByLabel("Public address")).toHaveCount(0);
    await expect(page.getByLabel("Trusted proxies")).toHaveCount(0);
  } finally {
    await admin.close();
  }
});

test("two areas together: the Server menu has the pages of both", async ({ page }, info) => {
  const admin = await Admin.open();
  try {
    await signInHolding(admin, page, unique(info, "Helpdesk"), ["email", "logs"]);
    await page.goto("/admin");
    await expect(serverNav(page).getByRole("link")).toHaveText(["Users", "Logs", "About"]);
    await audit(page, "the Server menu of two areas", { path: `/state/screens/settings-areas/server-menu-${info.project.name}.png`, fullPage: false });
  } finally {
    await admin.close();
  }
});

test("restarting takes the Server area; who can't is told who can", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "what the page says and offers: one tier");
  const admin = await Admin.open();
  try {
    // A setting waits for a restart: answered here, the shared server's settings stay as they are.
    await page.route("**/api/v1/settings", async (route) => {
      const response = await route.fetch();
      await route.fulfill({ response, json: { ...((await response.json()) as object), restartRequired: true } });
    });
    const waiting = page.getByRole("status").filter({ hasText: "Some saved settings apply after the server restarts." });
    const restart = page.getByRole("button", { name: "Restart now" });

    await signInHolding(admin, page, unique(info, "Converter"), ["transcoding"]);
    await page.goto("/admin/about");
    await expect(waiting).toContainText("Someone whose role has the Server settings can restart it.");
    await expect(page.getByRole("button", { name: "Import settings" })).toBeVisible();
    await expect(restart).toHaveCount(0);

    // None of the email settings needs a restart: nothing to say.
    await signInHolding(admin, page, unique(info, "Mailer"), ["email"]);
    await page.goto("/admin/about");
    await expect(page.getByRole("button", { name: "Import settings" })).toBeVisible();
    await settled(page);
    await expect(waiting).toHaveCount(0);

    await signInHolding(admin, page, unique(info, "Operator"), ["server"]);
    await page.goto("/admin/about");
    // The notice's and the page's own.
    await expect(waiting).toBeVisible();
    await expect(restart).toHaveCount(2);
  } finally {
    await admin.close();
  }
});

test("a server problem links to where it's fixed only for a role that opens that place", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "where the links lead: one tier");
  const admin = await Admin.open();
  try {
    await page.route("**/api/v1/system/problems", (route) =>
      route.fulfill({
        json: [
          { code: "ffmpeg_missing", severity: "error", params: { path: "/usr/bin/ffmpeg" } },
          { code: "errors_logged", severity: "warning", params: { count: "2" } },
          { code: "email_links_unavailable", severity: "warning", params: { missing: "smtp,publicUrl" } },
          { code: "library_folder_missing", severity: "warning", params: { library: "Movies", path: "/media" } },
          { code: "notification_failing", severity: "warning", params: { destination: "Phone" } },
          { code: "setting_unknown", severity: "warning", params: { setting: "transcoding.old_key", place: "/config/truckbed.toml" } },
        ],
      }),
    );
    const links = async () => {
      await page.goto("/admin/about");
      await page.getByRole("button", { name: "6 server problems" }).click();
      const panel = page.getByRole("dialog", { name: "Server problems" });
      await expect(panel.getByRole("listitem")).toHaveCount(6);
      // Fixed outside the dashboard: it says where, and links nowhere.
      await expect(panel.getByText("This server has no setting transcoding.old_key")).toContainText("It comes from /config/truckbed.toml:");
      await settled(page);
      return panel.getByRole("link").evaluateAll((all) => all.map((a) => a.getAttribute("href")));
    };
    await signInHolding(admin, page, unique(info, "Reader"), ["logs"]);
    expect(await links()).toEqual(["/admin/logs?level=error"]);
    // Without the email settings, the other half of what's missing.
    await signInHolding(admin, page, unique(info, "Operator"), ["server", "transcoding"]);
    expect(await links()).toEqual(["/admin/transcoding", "/admin/networking?field=server.public_url"]);
    await signInHolding(admin, page, unique(info, "Mailer"), ["email", "notifications"]);
    expect(await links()).toEqual(["/admin/users?field=email.smtp_host", "/admin/notifications"]);
  } finally {
    await admin.close();
  }
});

test("the palette doesn't offer a remembered page the account can't open", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "what the palette lists: one tier");
  const admin = await Admin.open();
  try {
    await signInHolding(admin, page, unique(info, "Mailer"), ["email"]);
    // As the admin's visits in the same browser left it.
    await page.addInitScript(() =>
      localStorage.setItem(
        "truckbed.palette.recent",
        JSON.stringify([
          { id: "go:admin:general", label: "General", hint: "Server settings", to: "/admin/general" },
          { id: "go:admin:users", label: "Users", hint: "Server settings", to: "/admin/users" },
          { id: "item:1", label: "A remembered title", to: "/item/1", kind: "movie" },
        ]),
      ),
    );
    await page.goto("/");
    const palette = await openPalette(page);
    await expect(palette.getByRole("group", { name: "Recent" }).getByRole("option")).toHaveText([/^Users/, /^A remembered title/]);
  } finally {
    await admin.close();
  }
});

test("settings that can't be loaded say so, with a retry, not that the account has no access", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "what the page says: one tier");
  const admin = await Admin.open();
  try {
    await signInHolding(admin, page, unique(info, "Mailer"), ["email"]);
    let broken = true;
    await page.route("**/api/v1/settings", (route) =>
      broken ? route.fulfill({ status: 400, json: { code: "invalid_settings", message: "the config file isn't valid TOML" } }) : route.fallback(),
    );
    await page.goto("/admin/users");
    const failed = page.getByRole("main").getByRole("alert").filter({ has: page.getByRole("button", { name: "Try again" }) });
    await expect(failed).toBeVisible();
    await expect(noAccess(page)).toHaveCount(0);
    broken = false;
    await failed.getByRole("button", { name: "Try again" }).click();
    await expect(page.getByLabel("Mail server")).toBeVisible();
  } finally {
    await admin.close();
  }
});

test("an open Server page follows a change of the role's areas without a reload", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "a live update of the page: one tier");
  test.setTimeout(60_000);
  const admin = await Admin.open();
  try {
    const refused = forbidden(page);
    const role = await signInHolding(admin, page, unique(info, "Changing"), ["email"]);
    const stream = page.waitForResponse((r) => new URL(r.url()).pathname === "/api/v1/events");
    await page.goto("/admin/users");
    await expect(page.getByLabel("Mail server")).toBeVisible();
    expect((await stream).status(), "the live event stream").toBe(200);
    await settled(page);
    const areas = async (settingsAreas: SettingsArea[]) => expect((await admin.api.patch(`/api/v1/roles/${role.id}`, { data: { settingsAreas } })).status(), "change the role").toBe(200);
    // On the same page: from one of its two parts to the other.
    await areas(["sign_in"]);
    await expect(page.getByRole("switch", { name: "Anyone can create an account" })).toBeVisible({ timeout: 20_000 });
    await expect(page.getByLabel("Mail server")).toHaveCount(0);
    await areas(["logs"]);
    await expect(noAccess(page)).toBeVisible({ timeout: 20_000 });
    await areas([]);
    await expect(page.getByRole("navigation", { name: "Server pages" })).toHaveCount(0, { timeout: 20_000 });
    await expect(noAccess(page)).toBeVisible();
    await settled(page);
    expect(refused, "requests the server refused").toEqual([]);
  } finally {
    await admin.close();
  }
});
