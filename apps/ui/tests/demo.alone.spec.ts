import type { ActiveSession, User } from "@truckbed/api-client";
import { expect, type APIRequestContext, type Page } from "@playwright/test";
import { adminApi, BASE, expectSignedIn, PASSWORD } from "./accounts";
import { demoBadge, demoNotice, OWN_PAGES, saidOnce, SERVER_PAGES, VISITOR } from "./demo";
import { noAccess, row, serverNav } from "./roles";
import { saveBar } from "./settings";
import { test } from "./test";
import { idle, settled } from "./wait";

/**
 * A demo server and its visitors, on the real server (docs/decisions.md, "Demo visitors"). With
 * `server.demo` on, every signed-out page offers the way in, so this runs alone, after the tiers
 * (`*.alone.spec.ts`, playwright.config.ts), and leaves the server as it was: the setting off, and
 * no visitor's account.
 *
 * The server lets one address in ten times in 15 minutes. The tests here enter three times.
 */

/** An account the tour makes to be looked at. */
const ADDRESSED = "demo-addressed";

const putDemo = (admin: APIRequestContext, demo: boolean | null) => admin.put("/api/v1/settings/server", { data: { demo }, headers: { "If-Match": "*" } });

async function users(admin: APIRequestContext): Promise<User[]> {
  const res = await admin.get("/api/v1/users");
  expect(res.status(), "users").toBe(200);
  return (await res.json()) as User[];
}

/** Runs `visit` on a demo server, then puts the server back. */
async function onDemo(visit: (admin: APIRequestContext) => Promise<void>) {
  const admin = await adminApi();
  try {
    expect((await putDemo(admin, true)).status(), "switch the demo on").toBe(200);
    await visit(admin);
  } finally {
    expect((await putDemo(admin, null)).status(), "switch the demo off").toBe(200);
    // What a visitor plays ends with their account.
    for (const made of (await users(admin)).filter((u) => u.visitor || u.username === ADDRESSED)) expect((await admin.delete(`/api/v1/users/${made.id}`)).status(), made.username).toBe(204);
    await admin.dispose();
  }
}

/** The saved interval between scans, as the settings form shows it. */
async function scanInterval(page: Page) {
  const res = await page.request.get("/api/v1/settings");
  expect(res.status(), "settings").toBe(200);
  const { values } = (await res.json()) as { values: { library: { scan_interval_minutes: number } } };
  return String(values.library.scan_interval_minutes);
}

/** Enters from the sign-in page. */
async function enter(page: Page) {
  await page.goto("/");
  await page.getByRole("button", { name: "Try the demo" }).click();
  await expectSignedIn(page);
}

/** Every refusal the page's requests get for being a visitor's, by code. */
function refusals(page: Page) {
  const seen = { hidden: [] as string[], readOnly: [] as string[], forbidden: [] as string[] };
  page.on("response", async (r) => {
    if (r.status() !== 403) return;
    const { code } = (await r.json()) as { code: string };
    const what = `${r.request().method()} ${r.url().replace(/^.*\/api\/v1/, "")}`;
    if (code === "demo_hidden") seen.hidden.push(what);
    else if (code === "demo_read_only") seen.readOnly.push(what);
    else seen.forbidden.push(what);
  });
  return seen;
}

test("a visitor enters, looks around the whole dashboard, and changes nothing", async ({ page }) => {
  await onDemo(async (admin) => {
    // Someone with an address, which a visitor isn't told.
    const added = await admin.post("/api/v1/users", { data: { username: ADDRESSED, password: PASSWORD, email: `${ADDRESSED}@example.org` } });
    expect(added.status(), "an account with an address").toBe(201);
    const refused = refusals(page);
    await enter(page);
    const me = await page.request.get("/api/v1/auth/me");
    expect(me.status()).toBe(200);
    const visitor = (await me.json()) as User;
    // What the other demo specs answer in the server's place is what it answers.
    expect(visitor).toMatchObject(VISITOR);
    expect(visitor.username).toMatch(/^visitor-[0-9a-f]{12}$/);

    // It says that it's a demo, and once what that means.
    await expect(demoBadge(page)).toBeVisible();
    await expect(demoNotice(page)).toBeVisible();
    await demoNotice(page).getByRole("button", { name: "Got it" }).click();
    await expect(demoNotice(page)).toHaveCount(0);
    await settled(page);
    await page.reload();
    await expect(page.getByRole("heading", { name: /Recently added/ }).first()).toBeVisible();
    await settled(page);
    await expect(demoNotice(page)).toHaveCount(0);
    await expect(demoBadge(page)).toBeVisible();

    // The account menu: their settings, without a profile or a security page.
    await page.getByRole("button", { name: /^Account: / }).click();
    const menu = page.getByRole("menu");
    await expect(menu.getByRole("menuitem")).toHaveText(["My settings", "Server settings", "Activity", "Sign out"]);
    await menu.getByRole("menuitem", { name: "My settings" }).click();
    await expect(page.getByRole("navigation", { name: "My settings pages" }).getByRole("link")).toHaveText(OWN_PAGES);
    for (const own of ["profile", "security"]) {
      await page.goto(`/settings/${own}`);
      await expect(noAccess(page), own).toBeVisible();
    }

    // Every Server page the menu lists opens, and nothing on one asks for what a visitor isn't shown.
    await page.goto("/admin");
    await expect(serverNav(page).getByRole("link")).toHaveText(SERVER_PAGES);
    for (const name of SERVER_PAGES) {
      await serverNav(page).getByRole("link", { name, exact: true }).click();
      await expect(page.getByRole("main").getByRole("heading", { level: 1 }), name).toBeVisible();
      await settled(page);
      await expect(page.getByRole("alert").filter({ hasText: /\S/ }), name).toHaveCount(0);
    }
    await page.goto("/admin/logs");
    await expect(noAccess(page)).toBeVisible();

    // Accounts: their own and those that aren't visitors, without an address.
    await page.goto("/admin/users");
    await expect(row(page, "Visitor").getByText("You", { exact: true })).toBeVisible();
    await expect(row(page, ADDRESSED)).toBeVisible();
    await expect(page.getByRole("main")).not.toContainText("example.org");
    const told = await page.request.get("/api/v1/users");
    expect(told.status()).toBe(200);
    const names = (accounts: User[]) => accounts.map((u) => u.username).sort();
    const accounts = (await told.json()) as User[];
    expect(names(accounts)).toEqual(names((await users(admin)).filter((u) => !u.visitor || u.id === visitor.id)));
    expect(names(accounts.filter((u) => u.email)), "addresses told").toEqual([]);
    await expect(page.getByText("Two-step sign-in off")).toHaveCount(0);

    // Nothing was refused so far: no page asks for what the server doesn't answer, and none
    // changes something of the server's by itself.
    await idle(page);
    expect(refused).toEqual({ hidden: [], readOnly: [], forbidden: [] });

    // A setting: refused with one message. What was typed stays, and so does the way to save it.
    await page.goto("/admin/libraries");
    const field = page.getByLabel("Scan every");
    const before = await scanInterval(page);
    await expect(field).toHaveValue(before);
    expect(before).not.toBe("361");
    await field.fill("361");
    await saveBar(page).getByRole("button", { name: "Save changes" }).click();
    await saidOnce(page, "a setting");
    await expect(field).toHaveValue("361");
    await expect(saveBar(page)).toBeVisible();
    await expect.poll(() => refused.readOnly).toEqual(["PUT /settings/library"]);
    await saveBar(page).getByRole("button", { name: "Discard" }).click();
    await page.reload();
    await expect(field).toHaveValue(before);
    expect(refused.hidden).toEqual([]);
  });
});

test("two visitors play at once, and each one's Activity shows their own playback", async ({ page, browser, playbacks }) => {
  await onDemo(async (admin) => {
    const found = await admin.get("/api/v1/search?q=Test%20Pattern%20One&limit=5");
    expect(found.status()).toBe(200);
    const movie = ((await found.json()) as { id: number; title: string }[]).find((i) => i.title === "Test Pattern One");
    expect(movie, "sample movie (dev/scripts/gen-media.sh)").toBeTruthy();

    const context = playbacks.watch(await browser.newContext({ baseURL: BASE, locale: "en-US", viewport: { width: 1440, height: 900 } }));
    const visitors = [page, await context.newPage()];
    try {
      for (const visitor of visitors) {
        await enter(visitor);
        // One tab plays, another shows Activity.
        const player = await visitor.context().newPage();
        await player.goto(`/play/${movie!.id}?t=0`);
        await expect(player.getByRole("slider", { name: "Seek" })).toBeVisible();
      }
      /** The playbacks the server tells an account of. */
      const told = async (api: APIRequestContext) => {
        const res = await api.get("/api/v1/playback");
        expect(res.status(), "playbacks").toBe(200);
        return ((await res.json()) as ActiveSession[]).map((x) => x.id);
      };
      await expect.poll(async () => (await told(admin)).length, "both play").toBe(2);
      const own = await Promise.all(visitors.map((visitor) => told(visitor.request)));
      expect(own.map((sessions) => sessions.length)).toEqual([1, 1]);
      expect(own.flat().sort(), "each one's own").toEqual((await told(admin)).sort());
      // Both are called Visitor: one line on each page is their own.
      for (const visitor of visitors) {
        await visitor.goto("/admin/activity");
        const table = visitor.getByRole("table", { name: "Playing now" });
        await expect(table.getByText("Test Pattern One")).toHaveCount(1);
        await expect(table.getByText("Visitor", { exact: true })).toHaveCount(1);
      }
    } finally {
      await context.close();
    }
  });
});
