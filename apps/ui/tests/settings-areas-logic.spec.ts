import { readFile } from "node:fs/promises";
import path from "node:path";
import { expect, type TestInfo } from "@playwright/test";
import type { SettingsView, User } from "@truckbed/api-client";
import i18next from "i18next";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { en } from "../src/i18n/en";
import { type Access, shows, useCanAny, UserContext } from "../src/lib/session";
import { canRestart, isServerPage, serverEntries, serverPages } from "../src/lib/settingsEntries";
import { matches } from "../src/lib/settingsSchema";
import { CASES, FINDS, holdsArea, PAGE_IDS, PAGES } from "./settings-areas";
import { test } from "./test";

/**
 * Which Server pages, settings and actions a role is offered, for every set of areas
 * (DESIGN.md §2.4, §11): the lists that the sub-nav, the settings search and the command palette
 * are drawn from. No page and no server, so it runs once, in the `logic` project; that the app
 * follows the lists is in settings-areas.spec.ts, for some of the sets.
 */

/** A viewer whose role gives nothing. */
const NOBODY: User = {
  id: 1,
  username: "sam",
  displayName: "Sam",
  roleId: 2,
  roleName: "Viewer",
  permissions: [],
  settingsAreas: [],
  visitor: false,
  allLibraries: true,
  libraryAccess: "role",
  libraryIds: [],
  ownLibraryIds: [],
  fileDetails: true,
  playlists: true,
  awaitingEmail: false,
  createdAt: 0,
  disabled: false,
  emailVerified: false,
  mfaSetupRequired: false,
  passkeys: 0,
  totpEnabled: false,
};

/**
 * `GET /settings` with every section, whatever the role: the server leaves out the sections of
 * other areas, and here the app's own check of each section's area has to.
 */
async function everySetting(info: TestInfo): Promise<SettingsView> {
  const file = path.join(info.project.testDir, "../../../settings.schema.json");
  const schema = JSON.parse(await readFile(file, "utf8")) as SettingsView["schema"];
  return { canRestart: true, envOverrides: [], metadataRefreshSuggested: false, restartRequired: false, schema, values: {}, versions: {} };
}

/** The app's English strings, without the module that also sets the document's language. */
const strings = () => i18next.createInstance().init({ lng: "en", resources: { en: { translation: en } }, interpolation: { escapeValue: false } });

/** Whether the account menu and the phone's page list lead `user` to the Server area. */
function hasWayIn(user: User) {
  function WayIn() {
    return String(useCanAny());
  }
  return renderToStaticMarkup(createElement(UserContext.Provider, { value: user }, createElement(WayIn))) === "true";
}

for (const { name, areas, permissions = [], pages } of CASES)
  test(`${name}: the lists offer what the role holds, and nothing else`, async ({}, info) => {
    const t = await strings();
    const user: User = { ...NOBODY, permissions: [...permissions], settingsAreas: [...areas] };
    const can: Access = (need) => shows(user, need);
    // Who holds no area isn't answered.
    const view = areas.length > 0 ? await everySetting(info) : undefined;

    expect(hasWayIn(user), "a way in").toBe(pages.length > 0);
    const offered = serverPages(t, view, can);
    expect(offered, "the pages, in order").toEqual(pages.map((id) => ({ id, label: PAGES[id] })));
    // At its address, a page the role doesn't open says "no access", not "nothing here".
    expect(PAGE_IDS.filter((id) => !isServerPage(id)), "pages the app doesn't know").toEqual([]);

    const entries = serverEntries(t, view, can);
    for (const { title, query, area, on } of FINDS) {
      const found = entries.filter((e) => e.title === title && matches(query, [e.title, e.description, e.id, ...(e.terms ?? [])]));
      expect(found, `finding ${title}`).toHaveLength(holdsArea(areas, area) ? 1 : 0);
      for (const { page } of found) {
        expect(offered.map((p) => p.id), `the page ${title} is on`).toContain(page);
        if (on) expect(page, `the page ${title} is on`).toBe(on);
      }
    }
    expect(canRestart(view, can), "restarting the server").toBe(holdsArea(areas, "server"));
  });
