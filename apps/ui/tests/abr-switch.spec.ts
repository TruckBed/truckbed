import { expect } from "@playwright/test";
import { setUp, showControls } from "./fixtures";
import { test } from "./test";

/**
 * ABR on top of a remux (docs/architecture.md, "Streaming and adaptive bitrate"): the sample MKV is
 * stream-copied as the top rendition and re-encoded below it, every rendition cut at the source's
 * keyframes, which are ~10.4 s apart (x264's default GOP). Picking a quality replaces the buffer
 * around the playhead; the new rendition's picture must show from there, not only from the next
 * keyframe.
 */

// The engine is the same at every tier: playwright.config.ts runs this file at lg only; the layout
// tiers are covered by the other specs.

test("picking a re-encoded quality under a remux shows it at once, mid-GOP", async ({ page }) => {
  const movie = await setUp(page, "player-abr-switch");
  const fetched: string[] = [];
  page.on("request", (r) => {
    const m = /\/([^/]+)\/(init\.mp4|\d+\.m4s)/.exec(r.url());
    if (m) fetched.push(`${m[1]}/${m[2]}`);
  });
  await page.goto(`/play/${movie}?t=0`);
  const video = () =>
    page.evaluate(() => {
      const v = document.querySelector("video");
      return { time: v?.currentTime ?? 0, height: v?.videoHeight ?? 0 };
    });

  // On the remux (the top rendition, 1080p), playing.
  await page.getByRole("button", { name: "Quality" }).click();
  await page.getByRole("menuitemradio", { name: /^1080p/ }).click();
  await page.keyboard.press("Escape");
  await expect.poll(async () => (await video()).height, { timeout: 30_000 }).toBe(1080);
  await expect.poll(async () => (await video()).time, { timeout: 30_000 }).toBeGreaterThan(0.5);

  // Down to the lowest rendition, early in the first segment (one source GOP, 0–10.4 s).
  const at = (await video()).time;
  expect(at).toBeLessThan(5);
  await showControls(page);
  await page.getByRole("button", { name: "Quality" }).click();
  await page.getByRole("menuitemradio").last().click();
  await page.keyboard.press("Escape");
  await expect.poll(async () => (await video()).height, { timeout: 30_000 }).toBeLessThan(1080);
  // Without a decoder restart the old picture stays frozen until the next keyframe (10.4 s).
  const shown = (await video()).time;
  expect(shown, `new rendition shown at ${shown} s (picked at ${at} s); fetched ${fetched.join(" ")}`).toBeLessThan(at + 3);
  expect(shown).toBeGreaterThanOrEqual(at - 0.5);
});

test("the player says how the quality on screen plays, not how the stream's best one does", async ({ page }) => {
  const movie = await setUp(page, "player-abr-says");
  await page.goto(`/play/${movie}?t=0`);
  const height = () => page.evaluate(() => document.querySelector("video")?.videoHeight ?? 0);
  const pick = async (item: "first" | "last") => {
    await showControls(page);
    await page.getByRole("button", { name: "Quality" }).click();
    // The first is Auto; the renditions follow it, best first.
    await (item === "last" ? page.getByRole("menuitemradio").last() : page.getByRole("menuitemradio", { name: /^1080p/ })).click();
    await page.keyboard.press("Escape");
  };
  const overlay = page.getByRole("complementary", { name: "Playback information" });
  const row = (name: string) => overlay.locator("dt", { hasText: name }).locator("xpath=following-sibling::dd[1]");
  const repackaged = "Repackaged by the server for this device; the picture isn't re-encoded.";
  const converted = /Converted by the server on its (processor|graphics card)\./;

  // The file's own picture, copied: the top rendition.
  await pick("first");
  await expect.poll(height, { timeout: 30_000 }).toBe(1080);
  await showControls(page);
  await page.getByRole("button", { name: "Playback information" }).click();
  await expect(row("Playback mode")).toHaveText(repackaged);
  await expect(row("Why the server converted it")).not.toContainText("A lower quality");

  // A rendition under it is converted, and the panel says so and why.
  await pick("last");
  await expect.poll(height, { timeout: 30_000 }).toBeLessThan(1080);
  await expect(row("Playback mode")).toHaveText(converted, { timeout: 15_000 });
  await expect(row("Why the server converted it")).toContainText("A lower quality than the file's own is playing");
  await expect(row("Why the server converted it")).toContainText("The container isn't supported");
  await showControls(page);
  await page.getByRole("button", { name: "Quality" }).click();
  await expect(page.getByRole("menu", { name: "Quality" })).toContainText(converted);
  await page.keyboard.press("Escape");

  // Back on the copy, it is repackaged again.
  await pick("first");
  await expect.poll(height, { timeout: 30_000 }).toBe(1080);
  await expect(row("Playback mode")).toHaveText(repackaged, { timeout: 15_000 });
  await expect(row("Why the server converted it")).not.toContainText("A lower quality");

  // hls.js has measured its downloads by now: the panel shows its estimate, and a report carries it.
  await expect(row("Connection speed")).toHaveText(/^[\d.,]+ (kbps|Mbps)$/);
  const report = page.waitForRequest((r) => /\/items\/\d+\/progress$/.test(r.url()) && typeof (r.postDataJSON() as { bandwidthBps?: unknown } | null)?.bandwidthBps === "number");
  await page.evaluate(() => document.querySelector("video")?.pause());
  expect(((await report).postDataJSON() as { bandwidthBps: number }).bandwidthBps).toBeGreaterThan(0);
});
