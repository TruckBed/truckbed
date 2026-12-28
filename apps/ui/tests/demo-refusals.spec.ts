import { expect, type Page } from "@playwright/test";
import { DEMO_SHOTS } from "./demo";
import { fakeLog, installDirectShell, installFakeShell, leavePlayer, sessionOf } from "./fakePlayer";
import { audit, openPlayer, setUp, showControls } from "./fixtures";
import { refuse } from "./hold";
import { test } from "./test";
import { unique } from "./unique";
import { idle, settled } from "./wait";

/**
 * What the server refuses on a demo, and on any server set never to convert video or to a total
 * rate for remote streams (docs/decisions.md, "Demo visitors", "Transcode slots", "A total rate for
 * remote streams"): what the page says of each, and that it says it once. The refusals are
 * answered here, as the server words them; demo.alone.spec.ts meets the real ones.
 */

/** The shot of a screen for review, one per size. */
const shot = (page: Page, name: string, tier: string) => page.screenshot({ path: `${DEMO_SHOTS}/${name}-${tier}.png` });

// ---- the player on a server that doesn't convert video -------------------------------------

const conversionOff = refuse(422, "conversion_off", "This server doesn't convert video, and this choice needs it.");
const PLAYBACK = "**/api/v1/items/*/playback";
type Start = { replacesSession?: string | null; forceTranscode?: boolean; burnSubtitle?: string | null; capabilities?: { maxHeight?: number | null } };

/**
 * Refuses the starts that need a conversion as such a server does, and answers the others. Lists
 * every start, and the sessions of those that were answered.
 */
async function neverConverts(page: Page) {
  const starts: Start[] = [];
  const sessions: string[] = [];
  await page.route(PLAYBACK, async (route) => {
    const start = route.request().postDataJSON() as Start;
    starts.push(start);
    if (start.forceTranscode || start.burnSubtitle || start.capabilities?.maxHeight) return conversionOff(route);
    const response = await route.fetch();
    const answer = (await response.json()) as { sessionId: string };
    sessions.push(answer.sessionId);
    return route.fulfill({ response, json: answer });
  });
  return { starts, sessions };
}

const loads = async (page: Page) => (await fakeLog(page)).loads.length;
type Fake = { paused: boolean; currentTime: number; fail(kind: string): void };
const engine = (page: Page) =>
  page.evaluate(() => {
    const { paused, currentTime } = (window as unknown as { __fakePlayer: Fake }).__fakePlayer;
    return { paused, currentTime };
  });
/** Fails the engine the way a device does that can't play the file. */
const failEngine = (page: Page) => page.evaluate(() => (window as unknown as { __fakePlayer: Fake }).__fakePlayer.fail("unsupported"));
const alert = (page: Page) => page.getByRole("alert").filter({ hasText: /\S/ });
const refusedChoice = (page: Page) => page.locator("[data-notice='choice']");
/** The choices of an open player menu: a menu's from tablets up, a sheet's on a phone. */
const choices = (page: Page) => page.getByRole("menuitemradio").or(page.getByRole("dialog").getByRole("radio"));

/** Plays the title on a fake engine, and goes to 12 seconds, so that a new start would show. */
async function playing(page: Page, movie: number) {
  await openPlayer(page, movie);
  await expect.poll(() => loads(page)).toBe(1);
  await page.keyboard.press("2");
  await expect(page.getByText("0:12 / 1:00")).toBeVisible();
  await showControls(page);
}

test("a quality the server would have to convert for: playback goes on, the menu goes back and a notice says why", async ({ page }, info) => {
  const movie = await setUp(page, unique(info, "demo-quality"));
  await page.addInitScript(() => ((window as unknown as { __fakeNoLevels: boolean }).__fakeNoLevels = true));
  await page.addInitScript(installFakeShell, 1);
  const { starts, sessions } = await neverConverts(page);
  await playing(page, movie);
  await page.getByRole("button", { name: "Quality" }).click();
  await expect(choices(page)).toHaveText(["Source", "720p", "480p", "360p"]);
  await choices(page).filter({ hasText: "480p" }).click();
  await expect(refusedChoice(page)).toHaveText("This server doesn't convert video, so that choice isn't available.");
  await expect(page.getByRole("status").filter({ hasText: "This server doesn't convert video" })).toHaveCount(1);
  await expect(choices(page).filter({ hasText: "Source" })).toHaveAttribute("aria-checked", "true");
  await expect(choices(page).filter({ hasText: "480p" })).toHaveAttribute("aria-checked", "false");
  await settled(page);
  await shot(page, "player-refused-quality", info.project.name);
  // The stream that was playing still is: not started again, nor paused, nor moved.
  await idle(page);
  expect(await engine(page)).toEqual({ paused: false, currentTime: 12 });
  expect(await loads(page)).toBe(1);
  expect(starts).toHaveLength(2);
  await expect(alert(page)).toHaveCount(0);
  // It is still the session the next start replaces, and the one that ends with the player.
  await choices(page).filter({ hasText: "360p" }).click();
  await expect.poll(() => starts.length).toBe(3);
  expect(starts.map((s) => s.replacesSession ?? null)).toEqual([null, sessions[0], sessions[0]]);
  const ended = page.waitForRequest((r) => r.method() === "DELETE" && r.url().endsWith(`/playback/${sessions[0]}`));
  await leavePlayer(page);
  await ended;
});

/** The answers of this page's starts get an image subtitle, which only the server can draw. */
async function withImageSubtitle(page: Page) {
  await page.route(PLAYBACK, async (route) => {
    const response = await route.fetch();
    if (response.status() !== 200) return route.fulfill({ response });
    const track = { key: "s8", language: "eng", title: null, codec: "hdmv_pgs_subtitle", format: "image", url: null, external: false, styled: false, isCommentary: false, isDefault: false, isForced: false, isHearingImpaired: false };
    return route.fulfill({ response, json: { ...((await response.json()) as object), subtitles: [track] } });
  });
}

/** Refuses a start that burns subtitles in; every other one goes on to the route before. */
async function refuseBurnIn(page: Page) {
  const starts: Start[] = [];
  await page.route(PLAYBACK, (route) => {
    const start = route.request().postDataJSON() as Start;
    starts.push(start);
    return start.burnSubtitle ? conversionOff(route) : route.fallback();
  });
  return starts;
}

/** The sample show, and its first episode for an account that has watched none of it. */
async function sampleShow(page: Page) {
  const search = await page.request.get("/api/v1/search?q=Test%20Pattern%20Show&limit=5");
  expect(search.status(), "search").toBe(200);
  const series = ((await search.json()) as { id: number; kind: string }[]).find((i) => i.kind === "series");
  expect(series, "the sample show (dev/scripts/gen-media.sh)").toBeTruthy();
  const next = await page.request.get(`/api/v1/items/${series!.id}/next-episode`);
  expect(next.status(), "its first episode").toBe(200);
  return { series: series!.id, episode: ((await next.json()) as { episode: { id: number } }).episode.id };
}

test("subtitles the server would have to draw in: playback goes on without them, and the series doesn't remember them", async ({ page }, info) => {
  await setUp(page, unique(info, "demo-burn-in"));
  const { series, episode } = await sampleShow(page);
  await installDirectShell(page);
  await withImageSubtitle(page);
  const starts = await refuseBurnIn(page);
  const saves: unknown[] = [];
  await page.route(`**/api/v1/items/${series}/track-preferences`, (route) => {
    if (route.request().method() === "PUT") saves.push(route.request().postDataJSON());
    return route.fallback();
  });
  await playing(page, episode);
  await page.getByRole("button", { name: "Subtitles", exact: true }).click();
  await choices(page).filter({ hasText: "English" }).click();
  await expect(refusedChoice(page)).toHaveText("This server doesn't convert video, so these subtitles can't be shown.");
  await expect(choices(page).filter({ hasText: "Off" })).toHaveAttribute("aria-checked", "true");
  await idle(page);
  expect(await engine(page)).toEqual({ paused: false, currentTime: 12 });
  expect(await loads(page)).toBe(1);
  expect(starts.map((s) => s.burnSubtitle ?? null)).toEqual([null, "s8"]);
  expect(saves, "a choice that wasn't available isn't remembered").toEqual([]);
  await leavePlayer(page);
});

test("remembered subtitles the server would have to draw in: the title starts without them", async ({ page }, info) => {
  await setUp(page, unique(info, "demo-remembered"));
  const { series, episode } = await sampleShow(page);
  await installDirectShell(page);
  await withImageSubtitle(page);
  const starts = await refuseBurnIn(page);
  await page.route(`**/api/v1/items/${series}/track-preferences`, (route) =>
    route.fulfill({ json: { preferences: { audio: null, subtitle: { language: "eng", title: null, isForced: false, isHearingImpaired: false, burn: false } } } }),
  );
  await openPlayer(page, episode);
  await expect(refusedChoice(page)).toHaveText("This server doesn't convert video, so these subtitles can't be shown.");
  await expect.poll(() => loads(page)).toBe(1);
  expect(starts.some((s) => s.burnSubtitle === "s8"), "the remembered track was asked for").toBe(true);
  await expect(alert(page)).toHaveCount(0);
  expect((await engine(page)).paused).toBe(false);
  await leavePlayer(page);
});

test("a title this device can't play without a conversion says so at Play, and offers only the way back", async ({ page }, info) => {
  const movie = await setUp(page, unique(info, "demo-no-start"));
  await installDirectShell(page);
  await page.route(PLAYBACK, conversionOff);
  await openPlayer(page, movie);
  await expect(alert(page)).toContainText("This server doesn't convert video.");
  await expect(alert(page)).toContainText("This device can't play the file as it is.");
  await expect(alert(page)).not.toContainText("Couldn't start playback.");
  await expect(alert(page).getByRole("button")).toHaveText(["Back", "Details"]);
  await expect(alert(page).getByRole("button", { name: "Back" })).toBeFocused();
  expect(await loads(page)).toBe(0);
  await audit(page, "no conversion at Play", { path: `${DEMO_SHOTS}/player-conversion-off-${info.project.name}.png`, fullPage: false });
  await alert(page).getByRole("button", { name: "Back" }).click();
  await expect(page).toHaveURL(/\/item\/\d+$/);
});

test("a file the device fails to play, on a server that doesn't convert: the device's failure, with nothing to try", async ({ page }, info) => {
  const movie = await setUp(page, unique(info, "demo-engine"));
  await installDirectShell(page);
  const { starts } = await neverConverts(page);
  await playing(page, movie);
  await failEngine(page);
  await expect.poll(() => starts.map((s) => Boolean(s.forceTranscode))).toEqual([false, true]);
  await expect(alert(page)).toContainText("This video can't play on this device.");
  await expect(alert(page).getByRole("button")).toHaveText(["Back", "Details"]);
  await alert(page).getByRole("button", { name: "Details" }).click();
  await expect(alert(page), "what the device said").toContainText("fake engine failure");
  await leavePlayer(page);
});

// ---- the total rate for remote streams ----------------------------------------------------

test("a server that sends all its connection carries says so at Play, and Try again asks again", async ({ page }, info) => {
  const movie = await setUp(page, unique(info, "demo-total-rate"));
  await installDirectShell(page);
  let full = true;
  await page.route(PLAYBACK, (route) =>
    full
      ? route.fulfill({
          status: 503,
          headers: { "Retry-After": "30" },
          json: { code: "remote_rate_limit", message: "The server is sending as many streams outside its network as its connection carries. Try again in a moment." },
        })
      : route.fallback(),
  );
  await openPlayer(page, movie);
  await expect(alert(page)).toContainText("The server is sending as many streams as its connection carries.");
  await expect(alert(page)).toContainText("Try again in a moment.");
  await expect(alert(page)).not.toContainText("Couldn't start playback.");
  await expect(alert(page).getByRole("button")).toHaveText(["Try again", "Back", "Details"]);
  expect(await loads(page)).toBe(0);
  await audit(page, "every place taken", { path: `${DEMO_SHOTS}/player-remote-rate-${info.project.name}.png`, fullPage: false });

  full = false;
  await alert(page).getByRole("button", { name: "Try again" }).click();
  await expect.poll(() => loads(page), { message: "a stream after Try again" }).toBe(1);
  await expect(alert(page)).toHaveCount(0);
  const first = (await fakeLog(page)).loads[0]!;
  expect(sessionOf(first.url), "the session that plays").toBeTruthy();
  expect((await engine(page)).paused).toBe(false);
  await leavePlayer(page);
});
