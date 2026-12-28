import type { User } from "@truckbed/api-client";
import { expect, type Page, type Route } from "@playwright/test";
import { signIn } from "./fixtures";
import { refuse } from "./hold";
import { fakePanels } from "./preferences";

/** What the demo specs share: demo.alone.spec.ts, demo-visitor.spec.ts and demo-refusals.spec.ts. */

/** Screenshots of the demo's screens, for review. */
export const DEMO_SHOTS = "/state/screens/demo";

/**
 * What a visitor's account answers, as `POST /auth/demo` makes it, with the role as the server
 * first makes it. demo.alone.spec.ts holds this against the server's own answer.
 */
export const VISITOR = {
  visitor: true,
  displayName: "Visitor",
  roleName: "Demo visitor",
  email: null,
  permissions: ["manage_libraries", "manage_plugins"],
  settingsAreas: ["server", "sign_in", "email", "library", "metadata", "transcoding", "playback", "plugins", "metrics", "appearance"],
  fileDetails: true,
  playlists: true,
  allLibraries: true,
  totpEnabled: false,
  passkeys: 0,
  mfaSetupRequired: false,
} satisfies Partial<User>;

/** The Server pages a visitor is shown, and the pages of their own settings. */
export const SERVER_PAGES = ["General", "Appearance", "Libraries", "Users", "Roles", "Transcoding", "Playback", "Networking", "Plugins", "Activity", "Statistics", "About"];
export const OWN_PAGES = ["Playback", "Subtitles", "Display", "Devices", "History"];

/** The server's answer to a change that isn't to the visitor's own data, and to a read it hides. */
export const readOnly = refuse(403, "demo_read_only", "this is a demo: it doesn't save changes to the server");
const hidden = refuse(403, "demo_hidden", "this is a demo: it doesn't show this");

const pathOf = (url: URL) => url.pathname.replace(/^\/api\/v1/, "");

/** What a visitor may change (`OWN_WRITES`, crates/api/src/demo.rs). */
const OWN_WRITE = /^\/(auth\/logout|me\/(history|preferences|quick-connect|sessions|views)|items\/(bulk\/played|\d+\/(playback|played|progress|track-preferences))|playback|playlists)(\/|$)/;

/** Whether the server hides this read from the visitor whose id is `own`. */
function isHidden(url: URL, own: number) {
  const path = pathOf(url);
  if (/^\/(system\/(logs|directories)|items\/\d+\/match\/candidates|plugins\/[^/]+\/http(\/.*)?)$/.test(path)) return true;
  if (path === "/events") return url.searchParams.get("logs") === "true";
  const account = /^\/users\/(\d+)(\/.*)?$/.exec(path);
  return account !== null && (!account[2] || Number(account[1]) !== own);
}

/**
 * The page belongs to a demo visitor, as far as it can tell. The session is the e2e admin's, whose
 * reads answer whatever the page asks; here the account answers as a visitor's, a change that
 * isn't the visitor's own is refused, and so is a hidden read. `asked` lists the hidden reads that
 * went out. The visitor's panels are answered here too, as a new account has them.
 */
export async function fakeVisitor(page: Page) {
  await signIn(page);
  const res = await page.request.get("/api/v1/auth/me");
  expect(res.status(), "who is signed in").toBe(200);
  const me = (await res.json()) as User;
  const visitor: User = { ...me, ...VISITOR, permissions: [...VISITOR.permissions], settingsAreas: [...VISITOR.settingsAreas], username: "visitor-0123456789ab", avatarUrl: null };
  const asked: string[] = [];
  await page.route("**/api/v1/**", (route) => {
    const url = new URL(route.request().url());
    if (route.request().method() !== "GET") return OWN_WRITE.test(pathOf(url)) ? route.fallback() : readOnly(route);
    if (!isHidden(url, me.id)) return route.fallback();
    asked.push(url.pathname + url.search);
    return hidden(route);
  });
  await page.route("**/api/v1/auth/me", (route) => route.fulfill({ json: visitor }));
  // Accounts come without their addresses and without how they sign in, invites not at all, and
  // of the playbacks only the visitor's own.
  await page.route(/\/api\/v1\/users(\?.*)?$/, async (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const response = await route.fetch();
    const users = (await response.json()) as User[];
    const json = users.map((u) => ({ ...u, ...(u.id === me.id ? visitor : {}), email: null, emailVerified: false, awaitingEmail: false, totpEnabled: false, passkeys: 0 }));
    return route.fulfill({ response, json });
  });
  const none = (route: Route) => (route.request().method() === "GET" ? route.fulfill({ json: [] }) : route.fallback());
  await page.route("**/api/v1/invites", none);
  await page.route("**/api/v1/playback", none);
  await fakePanels(page, {});
  return { asked, visitor };
}

const toasts = (page: Page) => page.getByRole("region", { name: /^Notifications/ }).getByRole("listitem");
/** The toast that says a change wasn't saved. */
export const readOnlyToast = (page: Page) => toasts(page).filter({ hasText: "The demo doesn't save changes" });

/** One toast says it, and nothing beside it does: no other toast, no error in a field, a dialog or a bar. */
export async function saidOnce(page: Page, what: string) {
  await expect(readOnlyToast(page), what).toHaveCount(1);
  await expect(toasts(page), `${what}: no other toast`).toHaveCount(1);
  await expect(page.getByRole("alert").filter({ hasText: /\S/ }), `${what}: no error beside it`).toHaveCount(0);
}

/** The badge that says the server is a demo. */
export const demoBadge = (page: Page) => page.getByText("Demo", { exact: true });
/** The notice on Home that says what a demo is. */
export const demoNotice = (page: Page) => page.getByRole("region", { name: "Welcome to the demo" });
