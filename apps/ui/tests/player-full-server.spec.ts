import { expect, type Page, type Route } from "@playwright/test";
import { fakeLog, installFakeShell, leavePlayer } from "./fakePlayer";
import { openPlayer, setUp, showControls } from "./fixtures";
import { test } from "./test";
import { unique } from "./unique";

/**
 * The player on a server whose conversion slots are all taken (docs/decisions.md, "Transcode
 * slots"): a lower quality of a repackaged file is refused, while its own picture still plays.
 * The shared server isn't filled for it: the answers for the converted qualities are made up.
 */

/** The segments of the sample's converted qualities; `copy` is its own picture, repackaged. */
const CONVERTED = /\/api\/v1\/playback\/[^/]+\/(?!copy)([^/]+)\/(init\.mp4|\d+\.m4s)/;

/** The server's answer for a conversion it has no slot for (`SessionError::Busy`). */
const full = (route: Route) =>
  route.fulfill({ status: 503, headers: { "Retry-After": "30" }, json: { code: "unavailable", message: "the server is already converting 4 videos on the processor; try again later" } });
/** And for a segment its encoder is late with (`SessionError::Timeout`): the same but for when to ask again. */
const late = (route: Route) => route.fulfill({ status: 503, headers: { "Retry-After": "1" }, json: { code: "unavailable", message: "timed out waiting for the encoder" } });

const video = (page: Page) =>
  page.evaluate(() => {
    const v = document.querySelector("video");
    return { at: v?.currentTime ?? 0, height: v?.videoHeight ?? 0 };
  });

test("a quality a full server refuses is given up at once: what was playing goes on, and a notice says why", async ({ page }, info) => {
  const movie = await setUp(page, unique(info, "player-full-server"));
  let starts = 0;
  page.on("request", (r) => {
    if (r.method() === "POST" && /\/api\/v1\/items\/\d+\/playback$/.test(r.url())) starts++;
  });
  const asked: string[] = [];
  await page.route(CONVERTED, async (route) => {
    const [, quality, file] = CONVERTED.exec(route.request().url())!;
    asked.push(`${quality}/${file}`);
    // A quality's first two requests go out together. Here the second refusal comes when the player is back on the copy.
    if (quality!.includes("720p") && file === "init.mp4") await page.waitForRequest(/\/copy[^/]*\/\d+\.m4s/);
    await full(route);
  });
  const notice = page.locator("[data-notice='choice']");
  const quality = (name: RegExp) => page.getByRole("menuitemradio", { name });
  /** Picks a quality in the menu, which stays open, and says where playback was. */
  const pick = async (name: RegExp) => {
    await showControls(page);
    await page.getByRole("button", { name: "Quality" }).click();
    const { at } = await video(page);
    await quality(name).click();
    return at;
  };
  /** Playback has gone on from `at`, in the file's own picture. */
  const goesOn = async (at: number) => {
    await expect.poll(async () => (await video(page)).at, { timeout: 10_000, message: `playback goes on from ${at} s; asked for ${asked.join(" ")}` }).toBeGreaterThan(at + 0.5);
    expect((await video(page)).height).toBe(1080);
  };

  // Auto starts on a low quality, before it has measured the connection. Nobody picked it: nothing is said.
  await page.goto(`/play/${movie}?t=0`);
  await goesOn(0);
  expect(asked.length, "a converted quality was asked for").toBeGreaterThan(0);
  await expect(notice).toHaveCount(0);

  // A pick goes back to Auto, and the notice says so.
  let at = await pick(/^480p/);
  await goesOn(at);
  await expect(quality(/^Auto/)).toHaveAttribute("aria-checked", "true");
  await expect(notice).toHaveText("The server is busy. Try again in a moment.");
  await page.keyboard.press("Escape");

  // Or to the quality that was held.
  await pick(/^1080p/);
  await page.keyboard.press("Escape");
  at = await pick(/^720p/);
  await goesOn(at);
  await expect(quality(/^1080p/)).toHaveAttribute("aria-checked", "true");
  await page.keyboard.press("Escape");
  expect(asked.filter((segment, i) => asked.indexOf(segment) !== i), "asked for again after a refusal").toEqual([]);

  // An encoder that is late with a segment also answers 503: that one is asked for again, and the pick stays.
  await page.unroute(CONVERTED);
  let lateOnce = 0;
  await page.route(CONVERTED, (route) => (lateOnce++ < 2 ? late(route) : route.fallback()));
  await pick(/^360p/);
  await expect.poll(async () => (await video(page)).height, { timeout: 15_000 }).toBe(360);
  await expect(quality(/^360p/)).toHaveAttribute("aria-checked", "true");
  expect(starts, "all of it in one playback").toBe(1);
});

test("a quality that needs a stream of its own and finds the server full: the player starts what was playing again, where it was", async ({ page }, info) => {
  const movie = await setUp(page, unique(info, "player-full-start"));
  // A stream with nothing to switch between: each quality is a new playback, which ends the one before it.
  await page.addInitScript(() => ((window as unknown as { __fakeNoLevels: boolean }).__fakeNoLevels = true));
  await page.addInitScript(installFakeShell, 1);
  const asked: (number | null)[] = [];
  await page.route("**/api/v1/items/*/playback", (route) => {
    const { capabilities } = route.request().postDataJSON() as { capabilities: { maxHeight?: number | null } };
    asked.push(capabilities.maxHeight ?? null);
    return capabilities.maxHeight ? full(route) : route.fallback();
  });
  await openPlayer(page, movie);
  await expect.poll(async () => (await fakeLog(page)).loads.length).toBe(1);
  await page.keyboard.press("2");
  await expect(page.getByText("0:12 / 1:00")).toBeVisible();
  await showControls(page);
  await page.getByRole("button", { name: "Quality" }).click();
  await page.getByRole("menuitemradio", { name: "480p", exact: true }).click();
  await expect(page.locator("[data-notice='choice']")).toHaveText("The server is busy. Try again in a moment.");
  await expect.poll(async () => (await fakeLog(page)).loads.map((load) => load.startSec)).toEqual([0, 12]);
  expect(asked).toEqual([null, 480, null]);
  await expect(page.getByRole("menuitemradio", { name: "Source" })).toHaveAttribute("aria-checked", "true");
  await expect(page.getByRole("alert")).toHaveCount(0);
  await leavePlayer(page);
});
