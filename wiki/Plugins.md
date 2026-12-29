Plugins add to what your server does without changing the server. They're installed and turned on from the dashboard, with no restart.

## Add your first plugin

1. Get a plugin's `.wasm` file. To try one, [build the examples](#example-plugins).
2. In Server → Plugins, choose **Install plugin** and pick the file.
3. Choose **Turn on**, read what the plugin asks for, and confirm.
4. Fill in its settings on its own page.

Installing, approving, setting up and removing plugins takes a role with "Manage plugins".

## What a plugin can do, and what it can't reach

A plugin can:

- react to what happens on the server (a title was added, someone finished watching);
- look up metadata from other sources;
- run scheduled tasks;
- answer requests from people signed in to the server;
- add to the app: results in search, pages and [scripts](#scripts).

A plugin runs in a sandbox inside the server. It can't read files, open network connections of its own or see the environment. It can only use what it asks for and you approve: network access to named hosts (or any host, if it asks for that), a private store for its data, the server events it listed, answering requests at the addresses it listed, and adding to the app.

[Scripts](#scripts) are the exception: they run in the app, outside the sandbox.

A request to a plugin tells it who is calling (account id, username, display name and what their role may manage). It never gets their cookies or sign-in tokens.

## Example plugins

Three plugins come with the source; they aren't in the server or its image.

| Plugin | What it does | Asks for |
|---|---|---|
| **Webhook notifier** (`webhook`) | Sends a message when a movie or show is added, someone finishes a title, a scan finishes or an account is created: JSON for scripts and Home Assistant, or a Discord or Slack-style chat message. Task: "Send a test message". | any host (the URL is yours), those four events |
| **Wikidata** (`wikidata`) | Finds movies and shows on Wikidata by IMDb/TMDB/TVDB id or by title and year, and fills in ids on other sites, genres, studios or network, release date, running time, and posters and logos from Wikimedia Commons. No account needed. | `www.wikidata.org`, `query.wikidata.org`, Commons image hosts |
| **TheTVDB** (`tvdb`) | Show, season and episode details from TheTVDB: titles and descriptions in your metadata language, air dates, running times, genres, network, age ratings (country of your choice), posters and episode stills. Needs your own API key (and PIN for user-supported keys) from thetvdb.com. | `api4.thetvdb.com`, `artworks.thetvdb.com`, storage (its sign-in token) |

Build them from a clone of the repository, with rustup installed:

```sh
dev/scripts/plugins.sh
```

The `.wasm` files are then in `target/plugins/wasm32-wasip2/release/`. To build in the development container instead, run `dev/truckbed image` once and then `dev/truckbed dev/scripts/plugins.sh`; the files are in `dev/state/target/plugins/wasm32-wasip2/release/`.

## Installing

- **Upload:** Server → Plugins → **Install plugin**, then pick the `.wasm` file.
- **Folder:** copy the `.wasm` file into the plugins folder and choose **Rescan folder**, or restart the server.

The plugins folder is `plugins` in the data folder (`/config/plugins` in the container) unless `plugins.directory` says otherwise. A plugin file can be at most 64 MiB. A new plugin starts **off**.

To update a plugin, install the new file. Installing, updating or removing one leaves the others running, with their state in memory and the events waiting for them. So does a rescan for every plugin whose file is the same.

**Removing** a plugin deletes its file, its stored data and your approval. Its settings stay in `truckbed.toml` until you remove them there.

To run no plugins at all, turn off **Run plugins** (`plugins.enabled`, default on) and restart.

## Approving what a plugin asks for

Turning a plugin on shows what it asks for, and confirming approves exactly that list:

- which hosts it may contact;
- whether it stores data;
- which events it sees;
- whether it answers requests, and at which addresses;
- what it adds to the app;
- whether it brings scripts, with a warning.

When an update asks for anything beyond what you approved, the plugin stops until you approve the new list (**Review and approve**). An update that asks for nothing new keeps running.

- An update that starts to answer requests asks for more. Changing the list of addresses of a plugin already approved to answer requests doesn't.
- An update that starts to add search results or pages, or starts to bring scripts, waits for approval. One that changes the results or pages of a plugin already approved to add to the app doesn't.

## States

| State | Meaning |
|---|---|
| Off | Installed, not running. |
| On | Running. |
| Needs approval | On, but this version asks for capabilities that weren't approved. |
| Needs settings | On, but its settings are invalid; the error says which one. |
| Stopped after crashing | Turned off after three crashes in a row; the error shows the last one. Turn it on again to retry. |

A plugin that crashes (or runs out of time or memory) is restarted on its next call. After three crashes in a row it's turned off, and the dashboard shows the last error.

Turning a plugin off, changing its settings, updating it and removing it stop the call it's in the middle of; nothing waits for a task to finish. That isn't counted as a crash. An event it was in the middle of isn't sent again.

## Settings

A plugin's settings are part of the server's settings: they appear on its page under Server → Plugins, are stored in `truckbed.toml` under `[plugin.<id>]`, and can be set from the environment like every other [setting](Configuration):

```toml
[plugin.webhook]
url = "https://example.com/hooks/truckbed"
events = ["item_added"]
```

```sh
TRUCKBED__PLUGIN__WEBHOOK__URL=https://example.com/hooks/truckbed
```

Changing them restarts the plugin with the new values.

A saved key stays when another setting changes, the address it is sent to included, and a plugin installed under the same id is given the settings saved for it. Whoever may manage plugins can therefore reach every key a plugin was given: grant "Manage plugins" with that in mind.

## Who sees what a plugin adds

- A plugin can add a section of results to Search, pages with their own entry in the navigation, and scripts.
- Everyone signed in sees what it adds, unless the plugin reserves it for roles that may manage users, libraries or plugins. Others don't see it.
- Only running plugins add anything: not one that is off, waits for approval or needs settings.
- Other open apps show a plugin's new additions at their next load, or when someone comes back to the app.

[Demo visitors](Demo-mode) don't get what plugins show.

## Scripts

A script is a plugin's own JavaScript, running inside the app for everyone who signs in and may use it.

> [!CAUTION]
> **A script runs inside the app with the full access of whoever is signed in, and nothing sandboxes it.** It can do anything that person can: read their data, act as them, and change the server if they're an admin. Approve a plugin's scripts only if you trust the plugin's author completely.

Scripts are off twice over. Without both of these, nothing is loaded:

- **The server setting** "Allow plugin scripts" (`plugins.allow_scripts`), in Server → Plugins under Plugin settings. Off by default; it applies when saved.
- **The plugin's approval.** Scripts are approved with the plugin, with the warning above. A plugin that starts to bring scripts waits for approval again.

Turning the setting on allows the scripts of every plugin whose scripts are approved, not only one. A script can't be unloaded: when one that ran is no longer allowed (the setting or the plugin turned off, the plugin removed or no longer approved, or someone signed out), the app reloads the page. It doesn't reload again within 30 seconds.

## Write a plugin

See the [plugin author's reference](https://github.com/TruckBed/truckbed/blob/main/docs/plugins.md) and the [Rust SDK](https://github.com/TruckBed/truckbed/blob/main/plugin-api/README.md).
