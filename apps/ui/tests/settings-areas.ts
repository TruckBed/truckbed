/**
 * What the settings areas specs share: settings-areas.spec.ts (the app) and
 * settings-areas-logic.spec.ts (the rule behind it, without a page).
 */

/** The Server pages, in the sub-nav's order. */
export const PAGES = {
  general: "General",
  appearance: "Appearance",
  libraries: "Libraries",
  users: "Users",
  roles: "Roles",
  transcoding: "Transcoding",
  playback: "Playback",
  networking: "Networking",
  plugins: "Plugins",
  notifications: "Notifications",
  activity: "Activity",
  statistics: "Statistics",
  logs: "Logs",
  about: "About",
} as const;
export type PageId = keyof typeof PAGES;
export const PAGE_IDS = Object.keys(PAGES) as PageId[];

const AREAS = ["server", "sign_in", "email", "library", "metadata", "transcoding", "playback", "plugins", "metrics", "logs", "notifications", "appearance"] as const;
export type Area = (typeof AREAS)[number];
type Permission = "manage_users" | "manage_libraries" | "manage_plugins";

/** Something the settings search and the palette can find, what finds it, the area it takes and, for a setting on a page not named like its category, that page. */
export const FINDS: { title: string; query: string; area: Area | "any"; on?: PageId }[] = [
  { title: "Server name", query: "TRUCKBED__SERVER__NAME", area: "server" },
  { title: "Restart now", query: "Restart now", area: "server" },
  { title: "Anyone can create an account", query: "TRUCKBED__AUTH__OPEN_SIGNUP", area: "sign_in" },
  { title: "HTTPS-only sign-in cookie", query: "TRUCKBED__AUTH__SECURE_COOKIES", area: "sign_in" },
  { title: "Mail server", query: "TRUCKBED__EMAIL__SMTP_HOST", area: "email" },
  { title: "Scan every", query: "TRUCKBED__LIBRARY__SCAN_INTERVAL_MINUTES", area: "library" },
  { title: "Metadata language", query: "TRUCKBED__METADATA__LANGUAGE", area: "metadata" },
  { title: "Highest quality", query: "TRUCKBED__TRANSCODING__MAX_HEIGHT", area: "transcoding" },
  { title: "Bitrate limit for remote streams", query: "TRUCKBED__PLAYBACK__REMOTE_MAX_BITRATE_MBPS", area: "playback" },
  { title: "Allow plugin scripts", query: "TRUCKBED__PLUGINS__ALLOW_SCRIPTS", area: "plugins" },
  { title: "Record system metrics", query: "TRUCKBED__METRICS__ENABLED", area: "metrics", on: "activity" },
  { title: "Log detail", query: "TRUCKBED__LOGGING__LEVEL", area: "logs" },
  { title: "Add destination", query: "Add destination", area: "notifications" },
  { title: "Custom themes", query: "Custom themes", area: "appearance" },
  { title: "Export settings", query: "Export settings", area: "any" },
];

/** A role that holds these areas and permissions, and the Server pages that opens. `inApp`: the app is walked with it too. */
type Case = { name: string; areas: readonly Area[]; permissions?: readonly Permission[]; pages: readonly PageId[]; inApp?: true };
export const CASES: Case[] = [
  { name: "no area", areas: [], pages: [], inApp: true },
  { name: "only email", areas: ["email"], pages: ["users", "about"] },
  // The sign-in settings are on two pages.
  { name: "only sign_in", areas: ["sign_in"], pages: ["users", "networking", "about"], inApp: true },
  { name: "only metrics", areas: ["metrics"], pages: ["activity", "about"] },
  { name: "only logs", areas: ["logs"], pages: ["logs", "about"] },
  { name: "only notifications", areas: ["notifications"], pages: ["notifications", "about"] },
  { name: "only appearance", areas: ["appearance"], pages: ["appearance", "about"] },
  {
    name: "every area but server",
    areas: AREAS.filter((a) => a !== "server"),
    pages: ["appearance", "libraries", "users", "transcoding", "playback", "networking", "plugins", "notifications", "activity", "logs", "about"],
    inApp: true,
  },
  {
    name: "every area",
    areas: AREAS,
    pages: ["general", "appearance", "libraries", "users", "transcoding", "playback", "networking", "plugins", "notifications", "activity", "logs", "about"],
  },
  { name: "every area and permission", areas: AREAS, permissions: ["manage_users", "manage_libraries", "manage_plugins"], pages: PAGE_IDS, inApp: true },
];

/** Whether a role with these areas holds `area`; `any`: one of them, whichever it is. */
export const holdsArea = (areas: readonly Area[], area: Area | "any") => (area === "any" ? areas.length > 0 : areas.includes(area));
