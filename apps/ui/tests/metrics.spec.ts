import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, type Route } from "@playwright/test";
import type { components } from "@truckbed/api-client";
import { WCAG_TAGS } from "./axe";
import { signIn } from "./fixtures";
import { Admin, forbidden, isPhone, noAccess, serverNav, unique } from "./roles";
import { test } from "./test";
import { idle, settled } from "./wait";

/**
 * The Metrics section of Server → Activity (DESIGN.md §11): one graph per measurement, a range
 * switch in the URL, graphs that read out as text and step through their points from the keyboard,
 * the reasons a graph is missing, and who sees the section. Most tests answer `GET /system/metrics`
 * themselves, so the graphs don't depend on the machine the tests run on; one reads the real
 * endpoint of the e2e server, and so do the ones about permissions. The metrics settings aren't
 * saved here (they need a restart, and every spec shares the server): the API tests cover saving
 * them.
 */

type Report = components["schemas"]["MetricsReport"];
type Point = components["schemas"]["MetricPoint"];

/** Screenshots for review, with the other screens' (`ui.spec.ts`). */
const SHOTS = "/state/screens/e2e";
const GB = 1024 ** 3;

async function axe(page: Page, what: string) {
  const result = await new AxeBuilder({ page }).withTags(WCAG_TAGS).analyze();
  const violations = result.violations.map((v) => `${v.id} (${v.impact}): ${v.nodes.map((n) => n.target.join(" ")).slice(0, 3).join(", ")}`);
  expect(violations, `${what}: axe`).toEqual([]);
}

/**
 * An hour of 10-second points: the processor climbs from 0 to 99 % and ends at 50 %, the
 * memory holds 2 GB of an 8 GB container limit, and two minutes in the middle are missing.
 */
function report(overrides: Partial<Report> = {}): Report {
  const to = Date.now();
  const from = to - 3600_000;
  const start = Math.ceil(from / 10_000) * 10_000;
  const points: Point[] = [];
  for (let i = 0; i < 360; i++) {
    if (i >= 170 && i < 182) continue;
    const last = i === 359;
    points.push({
      at: start + i * 10_000,
      cpu: last ? 50 : i % 100,
      memoryUsed: 2 * GB,
      memoryTotal: 8 * GB,
      gpuBusy: last ? 30 : 10,
      gpuMemoryUsed: GB,
      gpuMemoryTotal: 16 * GB,
      received: 1000,
      sent: last ? 2_500_000 : 125_000,
    });
  }
  return {
    range: "hour",
    from,
    to,
    stepSeconds: 10,
    enabled: true,
    sampleSeconds: 10,
    retentionDays: 30,
    sources: { cpu: true, memory: true, memoryLimit: true, gpu: { vendor: "amd", name: null, memory: true }, gpuUnavailable: null },
    points,
    ...overrides,
  };
}

/** Answers the metrics endpoint with `body` and returns the ranges asked for. */
async function answer(page: Page, body: (range: string) => Report): Promise<string[]> {
  const asked: string[] = [];
  await page.route("**/api/v1/system/metrics*", (route: Route) => {
    const range = new URL(route.request().url()).searchParams.get("range") ?? "hour";
    asked.push(range);
    return route.fulfill({ json: { ...body(range), range } });
  });
  return asked;
}

/** Nothing plays, whatever other tests start, so nothing above the section comes and goes. */
async function nothingPlays(page: Page) {
  await page.route("**/api/v1/playback", (route) => route.fulfill({ json: [] }));
  // What plays also arrives with the live events.
  await page.route("**/api/v1/events*", (route) => route.fulfill({ status: 503, body: "" }));
}

const section = (page: Page) => page.getByRole("region", { name: "Metrics", exact: true });
const graph = (page: Page, name: string) => section(page).getByRole("slider", { name, exact: true });
/** A graph with its title and figures. */
const figureOf = (page: Page, name: string) => section(page).getByRole("figure").filter({ has: page.getByRole("slider", { name, exact: true }) });
/** The names of the page's sections, in order. */
const sections = (page: Page) =>
  page
    .getByRole("main")
    .getByRole("region")
    .evaluateAll((all) => all.map((el) => document.getElementById(el.getAttribute("aria-labelledby") ?? "")?.textContent));

test("one graph per measurement, each with its figures as text, and the range in the URL", async ({ page }, info) => {
  test.skip(!["xs", "lg"].includes(info.project.name), "a phone's one column of graphs, and the grid every other size has");
  await signIn(page);
  const asked = await answer(page, () => report());
  await page.goto("/admin/activity");
  await expect(page.getByRole("heading", { name: "Activity", level: 1 })).toBeVisible();
  // Under what is playing, which explains them.
  await expect.poll(() => sections(page)).toEqual(["Library scans", "Full library index", "Playing now", "Metrics"]);
  if (!isPhone(page)) {
    await expect(serverNav(page).getByRole("link", { name: "Activity" })).toHaveAttribute("aria-current", "page");
    await expect(serverNav(page).getByRole("link", { name: "Metrics" })).toHaveCount(0);
  }

  for (const name of ["Processor", "Memory", "Graphics card", "Graphics card memory", "Data sent", "Data received"]) {
    await expect(graph(page, name), name).toBeVisible();
  }
  const cpu = graph(page, "Processor");
  await expect(cpu).toHaveAttribute("aria-valuetext", /^Now 50%\. Average \d+(\.\d)?% and peak 99% over the last hour\.$/);
  const cpuFigure = figureOf(page, "Processor");
  await expect(cpuFigure).toContainText("Now 50%");
  await expect(cpuFigure).toContainText(/Average \d+(\.\d)?% · Peak 99%/);
  // The memory's scale is the container's limit, and says so.
  await expect(figureOf(page, "Memory")).toContainText("In use, of the 8 GB the server's container may use.");
  await expect(figureOf(page, "Data sent")).toContainText("Now 20 Mbps");
  await expect(page.getByText(/no graphics card graphs/)).toHaveCount(0);

  // The line breaks where nothing was measured: two runs, so two subpaths.
  const subpaths = await cpuFigure.locator("svg path").last().getAttribute("d");
  expect(subpaths?.match(/M/g)?.length, "the gap in the middle").toBe(2);

  await settled(page);
  await axe(page, "Server → Activity, with graphs");
  await page.screenshot({ path: `${SHOTS}/pw-${info.project.name}-admin-activity-graphs.png`, fullPage: true });

  // The range switch: the URL keeps it, and the server is asked for it.
  await section(page).getByRole("combobox", { name: "Time range" }).click();
  await page.getByRole("option", { name: "Last 7 days" }).click();
  await expect(page).toHaveURL(/\/admin\/activity\?range=week$/);
  await expect.poll(() => asked.includes("week"), { message: "asked for a week" }).toBe(true);
  await expect(graph(page, "Processor")).toHaveAttribute("aria-valuetext", /over the last 7 days\.$/);
  await page.reload();
  await expect(page.getByRole("combobox", { name: "Time range" })).toHaveText("Last 7 days");
});

test("a graph steps through its points from the keyboard", async ({ page }, info) => {
  test.skip(!["lg", "tv"].includes(info.project.name), "arrow keys: a keyboard's and a remote's");
  await signIn(page);
  await answer(page, () => report());
  await page.goto("/admin/activity");
  const cpu = graph(page, "Processor");
  await cpu.focus();
  await expect(cpu).toBeFocused();
  await expect(cpu).toHaveAttribute("aria-valuetext", /^Now 50%/);
  const newest = Number(await cpu.getAttribute("aria-valuenow"));

  // Left: the point before the newest, read out as its time and value.
  await page.keyboard.press("ArrowLeft");
  await expect(cpu).toBeFocused();
  await expect(cpu).toHaveAttribute("aria-valuenow", String(newest - 1));
  await expect(cpu).toHaveAttribute("aria-valuetext", /^.+: 58%$/);
  const figure = figureOf(page, "Processor");
  await expect(figure).toContainText(/: 58%/);
  // Home: the oldest point; Escape: back to the summary.
  await page.keyboard.press("Home");
  await expect(cpu).toHaveAttribute("aria-valuenow", "0");
  await expect(cpu).toHaveAttribute("aria-valuetext", /^.+: 0%$/);
  await page.keyboard.press("Escape");
  await expect(cpu).toHaveAttribute("aria-valuetext", /^Now 50%/);
  await expect(figure).toContainText("Now 50%");
});

test("without a card the page says why, and nothing measured says so", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "what the section says: one tier");
  await signIn(page);
  let current = report({ sources: { cpu: true, memory: true, memoryLimit: false, gpu: null, gpuUnavailable: "intel" } });
  await answer(page, () => current);
  await page.goto("/admin/activity");
  await expect(graph(page, "Processor")).toBeVisible();
  await expect(page.getByText("Intel graphics cards aren't measured yet, so there are no graphics card graphs.")).toBeVisible();
  await expect(graph(page, "Graphics card")).toHaveCount(0);
  await expect(graph(page, "Graphics card memory")).toHaveCount(0);
  await expect(figureOf(page, "Memory")).toContainText("In use, of 8 GB.");

  // Recording off, nothing in the range.
  current = report({ enabled: false, points: [] });
  await page.reload();
  await expect(page.getByText(/^The server isn't recording metrics/)).toBeVisible();
  await expect(page.getByRole("heading", { name: "Nothing measured yet" })).toBeVisible();
  await expect(page.getByText("Nothing was recorded in this period.")).toBeVisible();
  await expect(section(page).getByRole("slider")).toHaveCount(0);
  // The settings that turn it on are in the same section.
  await expect(section(page).getByLabel("Record system metrics")).toBeVisible();
  await settled(page);
  await axe(page, "Server → Activity, nothing recorded");
});

test("the real server's figures come out as graphs", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "what the server measured: one tier");
  await signIn(page);
  // The e2e server samples every 10 s from the moment it starts.
  await expect
    .poll(
      async () => {
        const res = await page.request.get("/api/v1/system/metrics?range=hour");
        expect(res.status(), "GET /system/metrics").toBe(200);
        const body = (await res.json()) as Report;
        return body.points.filter((p) => p.cpu !== null).length;
      },
      { message: "a processor figure from the e2e server", timeout: 30_000 },
    )
    .toBeGreaterThan(0);
  await page.goto("/admin/activity");
  const cpu = graph(page, "Processor");
  await expect(cpu).toBeVisible();
  await expect(cpu).toHaveAttribute("aria-valuetext", /^Now \d/);
  await expect(graph(page, "Memory")).toBeVisible();
  await expect(graph(page, "Data sent")).toBeVisible();
  await expect(page.getByLabel("Record system metrics")).toBeChecked();
  await settled(page);
  await axe(page, "Server → Activity, the real server");
  await page.screenshot({ path: `${SHOTS}/pw-${info.project.name}-admin-activity-metrics.png`, fullPage: true });
});

test("another range leaves the page where it is", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "the graphs stay while others load: one tier");
  await signIn(page);
  await nothingPlays(page);
  await answer(page, () => report());
  await page.goto("/admin/activity");
  await expect(graph(page, "Processor")).toBeVisible();
  await settled(page);
  const range = section(page).getByRole("combobox", { name: "Time range" });
  await range.evaluate((el) => el.scrollIntoView({ block: "center", behavior: "instant" }));
  const before = await page.evaluate(() => window.scrollY);
  expect(before, "scrolled to the section").toBeGreaterThan(0);
  await range.click();
  await page.getByRole("option", { name: "Last 24 hours" }).click();
  await expect(graph(page, "Processor")).toHaveAttribute("aria-valuetext", /over the last 24 hours\.$/);
  await idle(page);
  expect(await page.evaluate(() => window.scrollY)).toBe(before);
  await expect(range).toBeFocused();
});

test("the search finds a metrics setting on Activity, and leads to it under the graphs", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "where the search leads: one tier");
  await signIn(page);
  await answer(page, () => report());
  await page.goto("/admin/activity?q=record%20system%20metrics");
  const results = page.getByRole("region", { name: "Activity", exact: true });
  await results.getByRole("link", { name: /^Record system metrics/ }).click();
  await expect(page).toHaveURL(/\/admin\/activity\?field=metrics\.enabled$/);
  const record = section(page).getByRole("switch", { name: "Record system metrics" });
  await expect(record).toBeFocused();
  await expect(page.locator("[data-highlight]")).toHaveCount(1);
  await expect(page.locator("[data-highlight]").getByRole("switch", { name: "Record system metrics" })).toBeVisible();
});

test("a link to a metrics setting still shows it once the graphs above it have arrived", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "the page scrolls back to the setting: one tier");
  await signIn(page);
  await nothingPlays(page);
  // The graphs come after the settings, as over a slow connection.
  let release = () => {};
  const held = new Promise<void>((resolve) => (release = resolve));
  await page.route("**/api/v1/system/metrics*", async (route) => {
    await held;
    await route.fulfill({ json: report() });
  });
  await page.goto("/admin/activity?field=metrics.enabled");
  const record = section(page).getByRole("switch", { name: "Record system metrics" });
  await expect(record).toBeFocused();
  release();
  await expect(graph(page, "Data received")).toBeAttached();
  await settled(page);
  await expect(record).toBeFocused();
  await expect(record).toBeInViewport({ ratio: 1 });
});

test("with only the metrics area, Activity is the Metrics section alone", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "what the role is shown: one tier");
  const admin = await Admin.open();
  try {
    const role = await admin.role({ name: unique(info, "Gauges"), settingsAreas: ["metrics"] });
    const user = await admin.user(unique(info, "gauges"), role.id);
    const refused = forbidden(page);
    const asked: string[] = [];
    page.on("request", (r) => asked.push(new URL(r.url()).pathname));
    await signIn(page, user.username);
    await page.goto("/admin");
    await expect(serverNav(page).getByRole("link")).toHaveText(["Activity", "About"]);

    const answered = page.waitForResponse((r) => new URL(r.url()).pathname === "/api/v1/system/metrics");
    await page.goto("/admin/activity");
    expect((await answered).status(), "GET /system/metrics").toBe(200);
    await expect(page.getByRole("heading", { name: "Activity", level: 1 })).toBeVisible();
    await expect(section(page).getByLabel("Record system metrics")).toBeVisible();
    await settled(page);
    expect(await sections(page)).toEqual(["Metrics"]);
    await expect(page.getByRole("button", { name: "Scan all" })).toHaveCount(0);
    await axe(page, "Server → Activity, only the metrics area");
    await page.screenshot({ path: `${SHOTS}/pw-${info.project.name}-admin-activity-metrics-only.png`, fullPage: true });
    expect(asked.filter((path) => /^\/api\/v1\/(playback|libraries\/activity)$/.test(path)), "requests for the other sections").toEqual([]);
    expect(refused, "requests the server refused").toEqual([]);
  } finally {
    await admin.close();
  }
});

test("without the metrics area, Activity has no Metrics section and doesn't ask for it", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "what the role is shown: one tier");
  const admin = await Admin.open();
  try {
    const role = await admin.role({ name: unique(info, "Hosts"), permissions: ["manage_users"] });
    const user = await admin.user(unique(info, "hosts"), role.id);
    const refused = forbidden(page);
    const asked: string[] = [];
    page.on("request", (r) => asked.push(new URL(r.url()).pathname));
    await signIn(page, user.username);
    await page.goto("/admin/activity");
    await expect(page.getByRole("region", { name: "Playing now" })).toBeVisible();
    await settled(page);
    expect(await sections(page)).toEqual(["Playing now"]);
    await expect(page.getByRole("combobox", { name: "Time range" })).toHaveCount(0);
    expect(asked, "what is playing").toContain("/api/v1/playback");
    expect(asked.filter((path) => path.startsWith("/api/v1/system/metrics")), "requests for the metrics").toEqual([]);
    expect(refused, "requests the server refused").toEqual([]);
  } finally {
    await admin.close();
  }
});

test("/admin/metrics is no page, also for who holds every area", async ({ page }, info) => {
  test.skip(info.project.name !== "lg", "which pages there are: one tier");
  await signIn(page);
  await page.goto("/admin/metrics");
  await expect(page.getByRole("heading", { name: "There's nothing here" })).toBeVisible();
  await expect(noAccess(page)).toHaveCount(0);
  await expect(page).toHaveURL(/\/admin\/metrics$/);
  // Nor is it in the page list.
  await expect(serverNav(page).getByRole("link", { name: "Activity" })).toBeVisible();
  await expect(serverNav(page).getByRole("link", { name: "Metrics" })).toHaveCount(0);
});
