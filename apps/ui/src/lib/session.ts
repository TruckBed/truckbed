import type { components, User } from "@truckbed/api-client";
import { createContext, useContext } from "react";

type Schemas = components["schemas"];

/** What a role can hold beside its settings areas. */
export type Permission = Schemas["Permission"];
/** A part of the server's settings, with the pages and actions that belong to it. */
export type SettingsArea = Schemas["SettingsArea"];

/** Every permission a role can hold, in the order the UI lists them. */
export const PERMISSIONS = ["manage_users", "manage_libraries", "manage_plugins"] as const satisfies readonly Permission[];

/** Every settings area, in the contract's order. */
export const SETTINGS_AREAS = Object.keys({
  server: 0,
  sign_in: 0,
  email: 0,
  library: 0,
  metadata: 0,
  transcoding: 0,
  playback: 0,
  plugins: 0,
  metrics: 0,
  logs: 0,
  notifications: 0,
  appearance: 0,
} satisfies Record<SettingsArea, 0>) as SettingsArea[];

/**
 * What a demo's visitor isn't shown, whatever their role gives: the reads the server hides from
 * them (its own folders, the search for a title's match, a plugin's own routes), how accounts
 * are reached and sign in, and their own name and sign-in, which are fixed.
 */
type NotForVisitors = "server_folders" | "match_search" | "plugin_routes" | "account_details" | "own_profile";
/** What a page, a control or its data can ask for; `any_area` is at least one settings area, whichever it is. */
export type Need = Permission | SettingsArea | "any_area" | NotForVisitors;
/** Whether the signed-in user is shown what is asked for (`useAccess`). */
export type Access = (need: Need) => boolean;

/** What a role gives, as a role and an account both carry it. */
type Granted = Pick<User, "permissions" | "settingsAreas">;

/** The signed-in user, provided by the app root once boot has finished. */
export const UserContext = createContext<User | null>(null);

export function useUser(): User {
  const user = useContext(UserContext);
  if (!user) throw new Error("useUser outside of a signed-in app");
  return user;
}

/** Whether a role gives a permission or an area (the two never share a name), or any area. */
const gives = ({ permissions, settingsAreas }: Granted, need: Permission | SettingsArea | "any_area"): boolean =>
  need === "any_area" ? settingsAreas.length > 0 : settingsAreas.some((a) => a === need) || permissions.some((p) => p === need);

/** What anyone else's role must give for each of `NotForVisitors`; `null`: every account has it. */
const NOT_FOR_VISITORS = {
  server_folders: "manage_libraries",
  match_search: "manage_libraries",
  plugin_routes: null,
  account_details: "manage_users",
  own_profile: null,
} as const satisfies Record<NotForVisitors, Permission | null>;
const notForVisitors = (need: Need): need is NotForVisitors => Object.prototype.hasOwnProperty.call(NOT_FOR_VISITORS, need);

/**
 * The one answer to "is this account shown X"; components ask through the hooks below. It is what
 * the account's role gives, except for a demo's visitor (docs/decisions.md, "What a demo visitor
 * may read and change"): the server answers them what is about accounts and playbacks
 * (`manage_users`), which no visitor's role gives, and leaves out `NotForVisitors`. What a visitor
 * changes is refused there, so the controls on what they are shown stay.
 */
export function shows(user: User, need: Need): boolean {
  if (notForVisitors(need)) {
    const permission = NOT_FOR_VISITORS[need];
    return !user.visitor && (permission === null || gives(user, permission));
  }
  return (user.visitor && need === "manage_users") || gives(user, need);
}

/**
 * Whether the signed-in user is shown what a permission covers. Controls and pages ask for what
 * the server checks for what they do (DESIGN.md §2.4).
 */
export function useCan(permission: Permission | NotForVisitors): boolean {
  return shows(useUser(), permission);
}

/** Whether the signed-in user's role holds a settings area, or any (`any_area`). */
export function useHolds(area: SettingsArea | "any_area"): boolean {
  return shows(useUser(), area);
}

/** The same checks as a function, for code that asks about several. */
export function useAccess(): Access {
  const user = useUser();
  return (need) => shows(user, need);
}

/** Whether the Server area exists for the user: they manage something, or are a demo's visitor. */
export function useCanAny(): boolean {
  const { permissions, settingsAreas, visitor } = useUser();
  return visitor || permissions.length > 0 || settingsAreas.length > 0;
}

/**
 * Whether the signed-in user may change a role or an account, or give the role out: it holds
 * no permission and no settings area their own role lacks. A visitor's controls are all there:
 * the server refuses each change, and says so.
 */
export function useReach(): (target: Granted) => boolean {
  const user = useUser();
  return (target) => user.visitor || (PERMISSIONS.every((p) => !gives(target, p) || gives(user, p)) && target.settingsAreas.every((a) => gives(user, a)));
}

/** Whether the server answers the signed-in user what the account `id` watched: a visitor only their own. */
export function useReadsHistoryOf(): (id: number) => boolean {
  const user = useUser();
  return (id) => id === user.id || (!user.visitor && gives(user, "manage_users"));
}

/** Whether the user's role shows file details (size, bitrate, codecs, file names). */
export function useFileDetails(): boolean {
  return useUser().fileDetails;
}

/** Whether the user's role gives them playlists: when not, nothing about playlists shows. */
export function usePlaylistsOn(): boolean {
  return useUser().playlists;
}

/**
 * What decides which data the server gives this user. When it changes, everything cached is
 * out of date (`components/LiveEvents.tsx`).
 */
export function accessKey(user: User): string {
  return JSON.stringify([
    user.id,
    user.roleId,
    [...user.permissions].sort(),
    [...user.settingsAreas].sort(),
    user.fileDetails,
    user.playlists,
    user.allLibraries,
    [...user.libraryIds].sort(),
  ]);
}
