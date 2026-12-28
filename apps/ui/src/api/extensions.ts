import type { components } from "@truckbed/api-client";
import { useQuery } from "@tanstack/react-query";
import { useCan } from "@/lib/session";
import { api, call } from "./client";
import { keys } from "./keys";

/**
 * What the signed-in account's running plugins add to the app (`GET /ui/extensions`,
 * `docs/plugins.md` UI extensions): slots, pages and scripts, already filtered to what the
 * account may use. The plugin admin mutations and saving server settings refetch it.
 */

type Schemas = components["schemas"];
type UiExtensions = Schemas["UiExtensionsView"];
export type PluginUiExtensions = Schemas["PluginUiExtensionsDto"];

/**
 * `wanted`: only asked for with an account that is shown what plugins add (`plugin_routes`, lib/session.ts).
 * A newly running plugin shows up when the app is next focused.
 */
export function useUiExtensions(wanted: boolean) {
  return useQuery({
    queryKey: keys.uiExtensions,
    queryFn: ({ signal }) => call(api.GET("/api/v1/ui/extensions", { signal })),
    enabled: wanted,
    staleTime: 60_000,
    refetchOnWindowFocus: true,
  });
}

/** A plugin page as the navigation lists it (`/plugin/:pluginId/:pageId`). */
export type PluginPageEntry = { pluginId: string; pluginName: string; pageId: string; title: string; to: string };

/** Every page the signed-in account's plugins add, in the list's order (plugins by id, pages as listed). */
function pluginPageEntries(extensions: UiExtensions | undefined): PluginPageEntry[] {
  return (extensions?.plugins ?? []).flatMap((p) =>
    p.pages.map((page) => ({
      pluginId: p.id,
      pluginName: p.name,
      pageId: page.id,
      title: page.title,
      to: `/plugin/${encodeURIComponent(p.id)}/${encodeURIComponent(page.id)}`,
    })),
  );
}

/** The plugin pages for the navigation: none until the list is in, none without plugins, none for an account that isn't shown them. */
export function usePluginPages(): PluginPageEntry[] {
  const shown = useCan("plugin_routes");
  const extensions = useUiExtensions(shown).data;
  return shown ? pluginPageEntries(extensions) : [];
}
