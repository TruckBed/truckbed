import { expect, type CDPSession, type Page } from "@playwright/test";
import { installDirectShell, leavePlayer, playDirect } from "./fakePlayer";
import { setUp, showControls } from "./fixtures";
import { test } from "./test";
import { unique } from "./unique";

/**
 * A press that is held on one of the player's controls (DESIGN.md §8): the controls stay for as long
 * as it lasts, and their 3 s start when it ends. The fake engine plays 60 s and only moves when told.
 */

type Point = { x: number; y: number };
type Press = { down(at: Point): Promise<unknown>; move(at: Point): Promise<unknown>; up(at: Point): Promise<unknown> };

const finger = (cdp: CDPSession): Press => ({
  down: (at) => cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [at] }),
  move: (at) => cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [at] }),
  up: () => cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] }),
});
const pointer = (cdp: CDPSession, pointerType: "mouse" | "pen"): Press => ({
  down: (at) => cdp.send("Input.dispatchMouseEvent", { type: "mousePressed", button: "left", buttons: 1, clickCount: 1, pointerType, ...at }),
  move: (at) => cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", button: "left", buttons: 1, pointerType, ...at }),
  up: (at) => cdp.send("Input.dispatchMouseEvent", { type: "mouseReleased", button: "left", clickCount: 1, pointerType, ...at }),
});

const seekBar = (page: Page) => page.getByRole("slider", { name: "Seek" });
const shown = (page: Page) => seekBar(page).evaluate((el) => getComputedStyle(el).pointerEvents !== "none");

/**
 * Lets `ms` pass on the stopped clock, and what that set off be drawn: a change of the volume that
 * comes after it is.
 */
async function pass(page: Page, ms: number) {
  await page.clock.runFor(ms);
  const percent = await page.evaluate(() => {
    const engine = (window as unknown as { __fakePlayer: { volume: number; setVolume(v: number): void } }).__fakePlayer;
    engine.setVolume(engine.volume === 0.5 ? 0.6 : 0.5);
    return engine.volume * 100;
  });
  await expect(page.getByRole("slider", { name: "Volume", includeHidden: true })).toHaveAttribute("aria-valuetext", `${percent}%`);
}

test("the controls stay while a finger, a mouse or a pen is held on one, and hide 3 s after it lifts", async ({ page }, info) => {
  const movie = await setUp(page, unique(info, "player-held-press"));
  await installDirectShell(page);
  await page.clock.install();
  await playDirect(page, movie);
  // From here on time passes only when the test says so.
  await page.clock.pauseAt(Date.now() + 60_000);
  const cdp = await page.context().newCDPSession(page);
  for (const [what, press] of Object.entries({ "a finger": finger(cdp), "a mouse": pointer(cdp, "mouse"), "a pen": pointer(cdp, "pen") })) {
    await showControls(page);
    const box = (await seekBar(page).locator("xpath=ancestor::*[@data-orientation][last()]").boundingBox())!;
    const at = (share: number) => ({ x: Math.round(box.x + box.width * share), y: Math.round(box.y + box.height / 2) });
    await press.down(at(0.5));
    await expect.poll(async () => Number(await seekBar(page).getAttribute("aria-valuenow")), what).toBeCloseTo(30, -0.5);
    await pass(page, 10_000);
    expect(await shown(page), `${what} is held still`).toBe(true);
    await press.move(at(0.75));
    await expect.poll(async () => Number(await seekBar(page).getAttribute("aria-valuenow")), `${what} goes on dragging`).toBeCloseTo(45, -0.5);
    await pass(page, 10_000);
    expect(await shown(page), `${what} is held still again`).toBe(true);
    await press.up(at(0.75));
    await expect.poll(() => page.evaluate(() => (window as unknown as { __fakePlayer: { currentTime: number } }).__fakePlayer.currentTime), `${what} lifts`).toBeGreaterThan(40);
    await pass(page, 2900);
    expect(await shown(page), `2.9 s after ${what} lifted`).toBe(true);
    await pass(page, 100);
    expect(await shown(page), `3 s after ${what} lifted`).toBe(false);
    // The next one starts from a thumb that isn't where it presses.
    await page.keyboard.press("2");
  }
  // On a button as on the seek bar.
  await showControls(page);
  const box = (await page.getByRole("button", { name: "Forward 10 seconds" }).boundingBox())!;
  const middle = { x: Math.round(box.x + box.width / 2), y: Math.round(box.y + box.height / 2) };
  await finger(cdp).down(middle);
  await pass(page, 10_000);
  expect(await shown(page), "a finger is held on a button").toBe(true);
  await finger(cdp).up(middle);
  await expect(page.getByText("0:22 / 1:00")).toBeVisible();
  await pass(page, 2900);
  expect(await shown(page), "2.9 s after it lifted").toBe(true);
  await pass(page, 100);
  expect(await shown(page), "3 s after it lifted").toBe(false);
  await cdp.detach();
  await leavePlayer(page);
});
