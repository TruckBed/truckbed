import { availableParallelism } from "node:os";
import { defineConfig } from "@playwright/test";

// UI checks against a real server started by dev/scripts/ui-e2e.sh (E2E_BASE). One project
// per DESIGN.md layout tier: a spec runs in the desktop's, `lg`, unless ROUTED below names the tiers
// it needs. Pure logic runs once, in the `logic` project.
//
// The run's size comes from the script. A full run (ui-e2e.sh with no arguments) sets
// E2E_FULL_RUN=1: a 15 s expect timeout, and a second try for a test that fails, which the script
// lists. A narrowed one (arguments or E2E_PW_ARGS) has the 5 s default, for quick iteration, and
// one try, so a failure being worked on shows as it is.
//
// Three phases (E2E_PHASE, set by the script). Two share one server: `tiers` runs the tier
// projects and `logic` in parallel, then `alone` runs the `*.alone.spec.ts` files one test at a
// time. Those change the shared server in a way other tests' pages can see (a server setting,
// an installed plugin, a paused worker, a theme offered to everyone), and put it back when they
// finish. Then `firstrun` runs the `*.firstrun.spec.ts` files, which set a new server up: once at
// the lg size and once at the phone's, each on a server of its own that nobody has set up.

/** An LG webOS 22 TV's browser, as it identifies itself. */
const TV_USER_AGENT =
  "Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/87.0.4280.88 Safari/537.36 WebAppManager";
const FULL_RUN = process.env.E2E_FULL_RUN === "1";
/** Each phase keeps its own results and report: a later one would otherwise clear an earlier one's. */
const PHASE = process.env.E2E_PHASE ?? "all";
const LG = { viewport: { width: 1440, height: 900 } };
const XS = { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 };

// Where each spec runs. A spec no list names runs at the desktop tier, `lg`, alone. It runs at another
// only when what it drives or asserts differs there: layout, overflow, accessibility, touch targets,
// focus, a remote's keys, pixels, a control with a form of its own. Those tiers are written here beside
// its name, with the reason. A test that differs at none of its spec's tiers skips all but one in its
// first line. The tablet tier holds the page sweep, the pixel screens and what is the tablet's own.
// tests/routing.spec.ts holds the files to these lists.
type Tier = "xs" | "md" | "lg" | "tv";
/** The specs that run anywhere but at `lg` alone, by name. */
export const ROUTED: readonly { spec: string; tiers: readonly Tier[]; why: string }[] = [
  { spec: "accounts.spec.ts", tiers: ["xs", "lg"], why: "forced two-step setup without a tab bar; the audit of the email form with its errors" },
  { spec: "activity.spec.ts", tiers: ["xs", "md", "lg", "tv"], why: "the playback table fits each width; a remote's arrow keys in it" },
  { spec: "add-destination.spec.ts", tiers: ["xs"], why: "a form or a menu is a sheet at a phone's bottom edge, where the tab bar and the toasts are" },
  { spec: "add-library-back.spec.ts", tiers: ["lg", "tv"], why: "a remote's Back" },
  { spec: "add-library.spec.ts", tiers: ["xs"], why: "a form or a menu is a sheet at a phone's bottom edge, where the tab bar and the toasts are" },
  { spec: "add-to-playlist-gone.spec.ts", tiers: ["xs", "lg"], why: "a phone's menu is a sheet" },
  { spec: "add-to-playlist.spec.ts", tiers: ["xs"], why: "a form or a menu is a sheet at a phone's bottom edge, where the tab bar and the toasts are" },
  { spec: "add-user.spec.ts", tiers: ["xs"], why: "a form or a menu is a sheet at a phone's bottom edge, where the tab bar and the toasts are" },
  { spec: "bar-stays-put.spec.ts", tiers: ["xs", "md", "lg"], why: "a phone's two bars, a tap on the account button (only a tablet has both)" },
  { spec: "branding.spec.ts", tiers: ["xs", "md", "lg", "tv"], why: "the logo's size in a phone's top bar, the collapsed and the open sidebar, and on a TV" },
  { spec: "codecs.spec.ts", tiers: ["xs", "lg"], why: "the audit of the page with a graphics card, whose facts are one column on a phone" },
  { spec: "demo-refusals.spec.ts", tiers: ["xs", "lg", "tv"], why: "where a toast stands beside the save bar, the TV's own sign-in page, a phone's player menus as sheets" },
  { spec: "demo-visitor.spec.ts", tiers: ["xs", "md", "lg", "tv"], why: "the Demo badge in a phone's top bar, the tablet's collapsed sidebar and the TV's; the notice and the sign-in page on a TV" },
  { spec: "dialog-focus.spec.ts", tiers: ["xs", "lg", "tv"], why: "a phone's menu is a sheet, a TV's Back is its remote's" },
  { spec: "dpad.spec.ts", tiers: ["tv"], why: "a remote control, in 10-foot mode" },
  { spec: "focus-recovery.spec.ts", tiers: ["lg", "tv"], why: "a remote's arrows, and the nearest control in the 10-foot layout" },
  { spec: "folder-picker.spec.ts", tiers: ["xs"], why: "a form or a menu is a sheet at a phone's bottom edge, where the tab bar and the toasts are" },
  { spec: "forms.spec.ts", tiers: ["xs"], why: "a form or a menu is a sheet at a phone's bottom edge, where the tab bar and the toasts are" },
  { spec: "grouping.spec.ts", tiers: ["xs", "lg", "tv"], why: "the audits of a grouped view on a phone, a remote's arrows" },
  { spec: "history.spec.ts", tiers: ["xs", "lg"], why: "the audits of an empty history and of one user's statistics at a phone's width" },
  { spec: "home-empty-layout.spec.ts", tiers: ["xs", "lg"], why: "the audit of the empty page on a phone" },
  { spec: "invites.spec.ts", tiers: ["xs"], why: "a form or a menu is a sheet at a phone's bottom edge, where the tab bar and the toasts are" },
  { spec: "library-view.spec.ts", tiers: ["xs", "lg", "tv"], why: "what is pinned over a phone's tab bar, a remote's arrows" },
  { spec: "look-badges.spec.ts", tiers: ["lg", "tv"], why: "a badge in a column of 10-foot width" },
  { spec: "look-contrast-modes.spec.ts", tiers: ["xs", "lg"], why: "a phone's current tab" },
  { spec: "look-marks.spec.ts", tiers: ["xs", "lg"], why: "a phone's current tab" },
  { spec: "look-video.spec.ts", tiers: ["xs", "lg", "tv"], why: "the scrim behind a phone's two rows of controls and behind 10-foot ones" },
  { spec: "look-widths.spec.ts", tiers: ["lg", "tv"], why: "10-foot widths" },
  { spec: "marks.spec.ts", tiers: ["xs"], why: "a form or a menu is a sheet at a phone's bottom edge, where the tab bar and the toasts are" },
  { spec: "match-layout.spec.ts", tiers: ["xs", "md", "lg", "tv"], why: "the dialog as a phone's sheet, under a finger on a tablet, at 10-foot size and by a remote's arrows" },
  { spec: "match.spec.ts", tiers: ["xs"], why: "a form or a menu is a sheet at a phone's bottom edge, where the tab bar and the toasts are" },
  { spec: "metrics.spec.ts", tiers: ["xs", "lg", "tv"], why: "one column of graphs on a phone; a remote's arrow keys on a graph" },
  { spec: "notifications.spec.ts", tiers: ["xs", "lg"], why: "the audits of the destination dialog, a sheet on a phone" },
  { spec: "perf.spec.ts", tiers: ["tv"], why: "what renders in 10-foot mode, for a TV's processor" },
  { spec: "pixels.spec.ts", tiers: ["xs", "md", "lg", "tv"], why: "the baselines, one per tier" },
  { spec: "play-offline.spec.ts", tiers: ["xs", "lg", "tv"], why: "a phone's menu is a sheet, a remote's OK on a card" },
  { spec: "player-held-press.spec.ts", tiers: ["xs"], why: "a finger held on a control: a phone; a mouse and a pen are held the same way there" },
  { spec: "player-keys.spec.ts", tiers: ["xs", "lg", "tv"], why: "the info panel at a phone's width, a remote's arrows and overscan margin" },
  { spec: "player-loading.spec.ts", tiers: ["xs", "lg", "tv"], why: "the audits on a phone's screen, a remote's Back" },
  { spec: "playlists.spec.ts", tiers: ["xs", "md", "lg", "tv"], why: "the only audit of the playlist pages, which the page sweep doesn't open" },
  { spec: "plugin-approval.spec.ts", tiers: ["xs"], why: "a form or a menu is a sheet at a phone's bottom edge, where the tab bar and the toasts are" },
  { spec: "plugin-pages-layout.spec.ts", tiers: ["xs", "md", "lg", "tv"], why: "the entry on a phone's Libraries tab or in the sidebar, collapsed on a tablet; the frame's size; a remote's way in and out" },
  { spec: "plugin-slots-layout.spec.ts", tiers: ["xs", "lg", "tv"], why: "long texts at a phone's width and in the TV's type; a remote's arrow keys" },
  { spec: "plugins.spec.ts", tiers: ["xs", "md", "lg", "tv"], why: "a crowded list and a page of long names fit each width" },
  { spec: "press-on-blur.spec.ts", tiers: ["xs", "lg", "tv"], why: "a finger's taps on the phone, a remote's arrows" },
  { spec: "recovery.spec.ts", tiers: ["xs", "md", "lg", "tv"], why: "a phone's bars and message, the tablet's collapsed sidebar with its tooltips, a remote's OK on a card" },
  { spec: "role-areas.spec.ts", tiers: ["xs", "lg", "tv"], why: "touch targets and taps in a phone's sheet, a remote's arrow keys over the checkboxes" },
  { spec: "roles.spec.ts", tiers: ["xs", "lg"], why: "the role and user dialogs are sheets on a phone" },
  { spec: "save-bar-focus.spec.ts", tiers: ["xs", "lg", "tv"], why: "the bar over a phone's tab bar, and over a TV's overscan margin with a remote's arrows" },
  { spec: "search-clear.spec.ts", tiers: ["xs", "lg"], why: "a fingertip-sized button in the field" },
  { spec: "settings-areas.spec.ts", tiers: ["xs", "lg"], why: "a phone reaches the Server pages from its page list; the audit of a two-area menu" },
  { spec: "settings-import.spec.ts", tiers: ["xs", "lg"], why: "the audit of a refused import's dialog, a sheet on a phone" },
  { spec: "settings-secret.spec.ts", tiers: ["xs", "lg"], why: "the audit of the field that asks again, above a phone's save bar" },
  { spec: "settings.spec.ts", tiers: ["xs", "lg"], why: "the leave guard from the tab bar, the search from a phone's page list, a user's menu as a sheet" },
  { spec: "shelf.spec.ts", tiers: ["xs", "lg"], why: "a finger's tap where a mouse has the arrows" },
  { spec: "shell-bridge.spec.ts", tiers: ["xs", "lg"], why: "a phone's tab bar and page list" },
  { spec: "shell.spec.ts", tiers: ["xs", "md", "lg", "tv"], why: "a phone's bars and tabs, the tablet's collapsed sidebar, a TV's overscan margins" },
  { spec: "table-keys.spec.ts", tiers: ["xs", "lg", "tv"], why: "fingertip-sized cells, links and the menu as a sheet on a phone; a remote's keys and 10-foot column widths" },
  { spec: "themes.spec.ts", tiers: ["xs", "lg"], why: "the audit of Home in an animated theme, with a phone's bars" },
  { spec: "tooltip.spec.ts", tiers: ["md", "lg"], why: "the links of the tablet's collapsed sidebar" },
  { spec: "touch-tablet.spec.ts", tiers: ["md"], why: "the phone's touch targets, on a tablet" },
  { spec: "touch.spec.ts", tiers: ["xs"], why: "touch input: a phone" },
  { spec: "ui.spec.ts", tiers: ["xs", "md", "lg", "tv"], why: "the page sweep: every page is audited at every size" },
];
/** Pure logic, no page and no server: the `logic` project runs these once, in the tier phase. */
export const LOGIC = [
  "api-logic.spec.ts",
  "health-logic.spec.ts",
  "held-changes-logic.spec.ts",
  "passkeys-logic.spec.ts",
  "player-logic.spec.ts",
  "plugin-slots-logic.spec.ts",
  "prepare-shapes.spec.ts",
  "routing.spec.ts",
  "series-playback.spec.ts",
  "settings-areas-logic.spec.ts",
  "strings.spec.ts",
  "unique.spec.ts",
];
/** Tests that change the shared server for everyone: the `alone` project, after the tiers. */
export const ALONE = "*.alone.spec.ts";
/** Tests that set a new server up: the `firstrun` projects, last. */
export const FIRST_RUN = "*.firstrun.spec.ts";
/** The specs routed to a tier. */
const routedTo = (tier: Tier) => ROUTED.filter(({ tiers }) => tiers.includes(tier)).map(({ spec }) => spec);
/** What `lg` leaves out, the project of every spec that no list names. */
const NOT_LG = [ALONE, FIRST_RUN, ...LOGIC, ...ROUTED.filter(({ tiers }) => !tiers.includes("lg")).map(({ spec }) => spec)];

export default defineConfig({
  testDir: "tests",
  testMatch: "*.spec.ts",
  outputDir: PHASE === "alone" || PHASE === "firstrun" ? `/state/playwright-results-${PHASE}` : "/state/playwright-results",
  // Pixel baselines (tests/pixels.spec.ts), committed. A missing one is written and fails the
  // test, so it can't go unnoticed: commit the PNG. Update on purpose with --update-snapshots
  // and review the PNGs.
  snapshotPathTemplate: "{testDir}/__screenshots__/{arg}-{projectName}{ext}",
  // A full run waits longer: a machine that runs every test at once is slower to first paint or
  // segment.
  expect: {
    timeout: FULL_RUN ? 15_000 : 5_000,
    // `threshold`: how far a pixel's color may be off before it counts as different. Playwright's
    // 0.2 takes #404040 for this dark theme's background; at 0.01 three steps of 255 count. The
    // dev image repeats these screens pixel for pixel, so nothing needs more room (tests/pixels.spec.ts
    // shows what is caught). `maxDiffPixels`: how many pixels may be different, for a machine that
    // draws an edge its own way. A number and not a share of the picture, which on a large screen is
    // room for a whole control: one icon in another color is about 40 pixels, a 6 px dot 16.
    toHaveScreenshot: { threshold: 0.01, maxDiffPixels: 10 },
  },
  fullyParallel: true,
  // A stray `test.only` would quietly narrow a full run to one test.
  forbidOnly: FULL_RUN,
  retries: FULL_RUN ? 1 : 0,
  // One per CPU on a machine with fewer than eight (a hosted CI runner has four).
  workers: Math.min(8, availableParallelism()),
  // The JSON report records every test's outcome per project (ran, skipped, failed), so two
  // runs can be compared, and the script counts the tests a narrowed run matched.
  reporter: [["list"], ["json", { outputFile: `/state/playwright-report-${PHASE}.json` }]],
  use: {
    baseURL: process.env.E2E_BASE ?? "http://127.0.0.1:8431",
    locale: "en-US",
    colorScheme: "dark",
    reducedMotion: "reduce",
    // A failure keeps its trace (DOM snapshots, console, actions): an intermittent one can't be rerun to look.
    trace: "retain-on-failure",
  },
  projects: [
    { name: "xs", testMatch: routedTo("xs"), use: XS },
    // DESIGN.md §4.9 tiers: xs < 600, md from 900 (tablet landscape), lg from 1200.
    { name: "md", testMatch: routedTo("md"), use: { viewport: { width: 1024, height: 768 }, hasTouch: true } },
    { name: "lg", testIgnore: NOT_LG, use: LG },
    // A TV: an LG webOS user agent, so 10-foot mode switches on by itself (DESIGN.md §12.4).
    { name: "tv", testMatch: routedTo("tv"), use: { viewport: { width: 1920, height: 1080 }, userAgent: TV_USER_AGENT } },
    { name: "logic", testMatch: LOGIC },
    // Tests that change the shared server for everyone: at the lg size, one at a time, after the tiers.
    { name: "alone", testMatch: ALONE, use: LG, fullyParallel: false, workers: 1 },
    // The first run of a server, which happens once: each project has its own (dev/scripts/ui-e2e.sh),
    // and no second try.
    { name: "firstrun", testMatch: FIRST_RUN, use: { ...LG, baseURL: process.env.E2E_FIRSTRUN_BASE }, fullyParallel: false, workers: 1, retries: 0 },
    { name: "firstrun-xs", testMatch: FIRST_RUN, use: { ...XS, baseURL: process.env.E2E_FIRSTRUN_XS_BASE }, fullyParallel: false, workers: 1, retries: 0 },
  ],
});
