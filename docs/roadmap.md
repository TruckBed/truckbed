# Roadmap

Where TruckBed is going, what is built and what comes next. TruckBed is pre-alpha: there are no releases yet. How the pieces work is in [`architecture.md`](architecture.md), the decisions behind them are in [`decisions.md`](decisions.md), and the defects and limits of what is built are in [`known-issues.md`](known-issues.md).

When work changes the status of an area, update this file in the same commit.

## Direction

TruckBed is for the owner who wants the last word on what their server does. It has to be easy for someone who has never run a server, and it must never be the reason someone who has can't get their way. Four commitments follow from that ([decision](decisions.md#what-truckbed-is-for)), and every area below is measured against them:

- **It works unconfigured.** A fresh server needs a setup token and a folder of media. Every feature ships with the choice a first-time owner would have made.
- **Every choice is the owner's.** Whatever the server decides by default can be changed: in the dashboard, in `truckbed.toml` or by environment variable, and per role where people differ.
- **It carries the owner's name.** People who sign in see the owner's name, logo and colors from the sign-in page to the player. TruckBed's own name stays on the About page, with its license notices.
- **It is a base to build on.** A stable API, events and sandboxed plugins let an owner add what their service needs without a fork, and the server holds up when its audience outgrows one household.

What each commitment still lacks is under [Toward the direction](#toward-the-direction).

## Before the first release

*Proposed list, for the maintainer to edit.* The first tagged release is the server and the web UI. The Android shell, the desktop and TV apps, Intel QSV, the Seerr plugin and further plugin UI extensions wait until after it.

- [ ] **Use it for real:** the release image on a real library for a week, with one TV, one phone and one slow connection. Each untried path in [`known-issues.md`](known-issues.md#limits-and-untried-paths-by-feature) is either tried or moved to after the release, and one real message goes through each kind of notification destination.
- [ ] **Release mechanics:** the tag scheme and a changelog ([review findings](known-issues.md#tests-build-and-ci)).
- [ ] **Compatibility starts at the first tag:** apply the [policy](decisions.md#api-and-bridge-compatibility-policy) from that tag on.
- [ ] **Decide the size budgets** ([open question](#open-questions)).
- [ ] **The repository's first push:** the workflows no push has run yet (the docs-only job, `:edge`, the wiki) pass, and the [settings the docs rely on](development.md#repository-settings) are switched on.

## Status

| Area | Status |
|---|---|
| [Foundations](#foundations) | Done |
| [Library and metadata](#library-and-metadata) | Done |
| [Accounts and sign-in](#accounts-and-sign-in) | Done |
| [Transcoding](#transcoding) | Software, VAAPI and NVENC done; QSV next |
| [Streaming and adaptive bitrate](#streaming-and-adaptive-bitrate) | Done |
| [Dashboard and settings](#dashboard-and-settings) | Done |
| [Web UI, TV mode and touch](#web-ui-tv-mode-and-touch) | Done |
| [Plugins](#plugins) | v1 done |
| [Player and platform interfaces](#player-and-platform-interfaces) | Done |
| [Desktop and mobile apps](#desktop-and-mobile-apps) | Planned, after the first release |
| [TV apps](#tv-apps) | Android TV spike next; webOS and Tizen apps planned, with their own UI |
| [API compatibility](#api-compatibility) | Policy decided; tooling planned |
| [Toward the direction](#toward-the-direction) | Planned |
| [Later](#later) | Planned |

"Done" means built and tested. What is known to be wrong, limited or untried in a built area is in [`known-issues.md`](known-issues.md).

### Foundations

**Done:** Cargo and pnpm workspaces with a host toolchain for day-to-day work and a Docker dev image for the real-tool and browser tests (`dev/truckbed`), the typed settings registry, the event bus, OpenAPI export with a generated TS client and drift check, a synthetic sample-media generator, the release image, and CI on GitHub Actions.

### Library and metadata

**Done:** movie and TV libraries on a generic `items` schema, the scanner and file watcher with periodic rescans, quick scans with a separate pausable index of the files ([decision](decisions.md#scans-are-quick-the-index-is-separate)), vanished files kept for 30 days with their titles hidden ([decision](decisions.md#a-scan-never-deletes-at-once)), ffprobe with keyframe, chapter and commentary detection, local NFO and artwork, TMDB, watch state and resume, next episode, audio and subtitle choices remembered per series, and default audio and subtitle languages per account and role. A wrong match is fixed from a title's page: search the provider, pick the entry, or go back to automatic matching ([decision](decisions.md#fixing-a-wrong-match)).

**Not yet:**
- A better copy that sits beside the old one for a scan is a second title: when the old file goes, its watch state is hidden with it and deleted 30 days later. Merging the two needs versions of a title.
- People data (cast and crew pages, people in the command palette).
- Collections and item deletion (and the bulk actions that need them).

### Accounts and sign-in

**Done:** first-run setup, configurable roles with permissions and per-library access, open sign-up, invites, email confirmation and password reset over SMTP, two-step sign-in (TOTP with recovery codes, passkeys), passwordless passkey sign-in, quick connect, devices and session management.

**Not yet:** the per-role settings that belong to unbuilt features ([roles](decisions.md#roles-and-permissions)).

### Transcoding

**Done:** direct play, remux and transcode with reasons; software (x264), VAAPI (tested on AMD, including an RDNA 4 card with the release image's own Mesa 25.0; Intel tone mapping on the GPU) and NVENC (tested on a Pascal card: decode, scale, tone mapping and encode on the GPU); audio track choice; WebVTT conversion; burn-in of image subtitles and styled ASS; HDR → SDR tone mapping (GPU on Intel and NVIDIA, CPU elsewhere); a file the GPU refuses to decode is decoded on the CPU and still encoded on the GPU.

**Next:** Intel QSV, waiting on test hardware.

**Not yet:**
- HDR output for clients that show HDR *(planned)*. A converted video is always 8-bit H.264, so HDR reaches such a client only when the video is copied; it needs a 10-bit encoder (HEVC or AV1).
- Deinterlacing *(planned)*. The scan doesn't read a file's field order and no conversion has a deinterlacer, so DVD rips and interlaced TV recordings show comb lines on movement when they are converted.
- Dolby Vision by profile *(planned)*. Every Dolby Vision file is handled alike. Profile 5 has no HDR10 base layer: copied to an HDR client without Dolby Vision it shows green and purple, and its conversion for SDR clients starts from an unknown transfer.

### Streaming and adaptive bitrate

**Done:** HLS ladders with lazy per-rendition encoding on one segment timeline, encoder-speed feedback that caps Auto below slow renditions, in-place quality switching, the Auto fallback from direct play to an adaptive stream ([decision](decisions.md#quality-switching-works-like-youtubes)), and [qualities made ahead of time](decisions.md#qualities-made-ahead-of-time) for a server with no fast encoder.

### Dashboard and settings

**Done:** schema-driven server settings with search, defaults, reset, restart flow, conflict detection, audit log and export/import; My settings; Activity, live logs, devices and the problems indicator; a live event stream; system metrics over time; notifications; themes, and the server's name and logo.

**Not yet:** localized setting descriptions (they're server English).

### Web UI, TV mode and touch

**Done:** the UI in [`DESIGN.md`](../DESIGN.md): app shell, browse and details, player, settings, the power-user layer (command palette, shortcuts, multi-select, filter builder, smart views), 10-foot mode with spatial navigation and remote Back keys, touch gestures and bottom sheets, and axe and pixel-baseline tests at four screen sizes.

**Not yet:**
- Storybook and component-level visual baselines (page-level pixel baselines cover the screens meanwhile).
- Reordering smart views.
- Real-TV profiling of the 10-foot UI.

**Also wanted in the UI:**
- A Trailer action on the details page; the scanner skips trailer files *(planned)*.
- "Open file location" on the details page, for who manages libraries *(planned)*.
- Specials named "Special · Title" *(planned)*.
- Absolute and anime episode numbering, chosen per series *(planned)*.
- A credits marker that counts a title as watched *(planned)*.
- Skip intro and Skip credits in the player, from [markers](#later) *(planned)*.
- Chapter cards *(planned)*.
- An Atmos badge on cards *(planned)*.
- A Density setting; the server stores the preference and nothing reads it *(planned)*.
- An ambient tint from the backdrop on the details page *(planned)*.
- A "You're all caught up" state *(planned)*.
- A user setting for ignoring leading articles when sorting; the server drops the English ones for everyone *(planned)*.
- Parental controls *(planned)*.
- Gamepad input *(planned)*.

### Plugins

**Done:** the WebAssembly plugin host with event hooks, metadata providers, scheduled tasks and settings; capability approval; install by upload or plugins folder; the Rust SDK; example plugins (webhook, Wikidata, TheTVDB); the Server → Plugins pages; [HTTP routes](decisions.md#plugin-routes) under `/api/v1/plugins/{id}/http/…`; and, on the routes, [UI extensions](decisions.md#plugin-ui-extensions): a section of results with actions in search, pages shown in a sandboxed frame with a bridge to the plugin's own routes, and, with `plugins.allow_scripts` on and its own approval, scripts that run in the app. Reference: [`plugins.md`](plugins.md).

**Later:** installing from repositories with signing, and the Seerr plugin again, in a repository of its own ([decision](decisions.md#the-seerr-plugin)). Sign-in providers are under [Toward the direction](#toward-the-direction).

### Player and platform interfaces

**Done:** the `Player` and `Platform` interfaces, the versioned shell bridge with its optional members (stream tokens, native subtitles, safe areas, Switch server, picture-in-picture hints), and a fake engine in the tests ([decision](decisions.md#player-and-platform-interfaces)).

### Desktop and mobile apps

**Done:** spikes that settled the stack: [Capacitor for mobile](decisions.md#mobile-shell-capacitor), [Tauri with the web player for desktop](decisions.md#desktop-shell-tauri-with-the-web-player), both loading the UI from the server.

**First:** the web app installed from a phone's browser *(planned)*. It needs a web app manifest that carries the server's name and icon ([what is missing](#it-carries-the-owners-name)), and a browser offers to install only over HTTPS.

**Android shell** ([decision](decisions.md#android-shell)): out of the tree at the tag `archive/android-shell`, to return after the first release. It has a server picker and Media3 playback, runs on an emulator and has had a first look on one phone. What has to be settled when it returns is in [`known-issues.md`](known-issues.md#the-android-shell).

**Next,** after the first release: the Android app, the desktop shell, store work (signing, listings, review requirements, update channels).

**Not yet:** libmpv as an optional desktop engine for a "play the original" mode.

### TV apps

**Next:** an Android TV spike: a WebView shell loading the server UI in 10-foot mode on a mid-range device and a low-end stick (Chromecast HD or Fire TV Lite class), measuring start-up, D-pad latency, scroll frame rate and memory, with Media3 behind `Player` for one title. Fallback: a lighter build (`preact/compat`), then a native Android TV UI in its own repo.

**Planned:** webOS and Tizen apps with a UI of their own, each in its own repository, against the HTTP API ([decision](decisions.md#webos-and-tizen-apps-bring-their-own-ui)). Nothing of them is built.

### API compatibility

The [policy](decisions.md#api-and-bridge-compatibility-policy) is decided. Still to build: feature flags in `GET /system/info`, a client kind and version header, and a CI check for breaking changes in `openapi.json`, before the first store release at the latest.

## Toward the direction

*Proposed list, for the maintainer to edit.* What the four [commitments](#direction) still lack. Each line says what is there today, so the gap is plain; none of it is built.

### It works unconfigured

- **A guided first run** *(planned)*. Setup ends once the admin account exists, and the first library is added from the dashboard. The first run would go on to offer a library, show what the hardware check found and test the address other people will use.
- **Releases** *(planned)*. An owner builds the image from source today. Tagged versions with a changelog and upgrade notes are part of [the first release](#before-the-first-release).
- **An update notice** *(planned)*. Nothing tells an owner that a newer version exists.
- **Translations of the UI** *(planned)*. Every string goes through `src/i18n/`, and English is the only language that ships.
- **Scheduled backups** *(planned)*. The database is copied before an upgrade changes it; any other backup is the owner's own job.

### Every choice is the owner's

- **Setup declared in the config file** *(planned)*. Settings can live in `truckbed.toml` and the environment, but libraries, roles, themes and notification destinations are made in the dashboard and kept in the database. An owner who keeps their server in a repository wants those declared too.
- **API keys** *(planned)*. A script or an outside system signs in as an account and holds its session. A key with permissions of its own, made and revoked in the dashboard, takes that place.
- **Fixed values that are an owner's call** *(planned)*. Some values an owner has reason to change are constants: how long a vanished file is kept (30 days), how long a demo visitor lasts (24 hours), and the retry delays and burst guard of notifications. Each becomes a setting or gets its reason written into [the decision](decisions.md#a-setting-is-an-owners-choice).
- **A Home the owner arranges** *(planned)*. Home shows the same rows in the same order on every server. An owner would choose the rows, their order and the titles to feature, per role where audiences differ.
- **Limits per device** *(planned)*. Stream and conversion limits count per account and per server.
- **A choice among several NVIDIA cards** *(planned)*. The first card is always used.

### It carries the owner's name

- **The browser tab and the installed app** *(planned)*. An uploaded logo replaces TruckBed's mark in the app, but the favicon stays TruckBed's and there is no web app manifest, so an installed app can't carry the server's name and icon.
- **A logo per theme** *(planned)*. One logo serves dark and light themes.
- **The sign-in page** *(planned)*. It shows the server's name and logo. A welcome text, a background and links of the owner's own (terms, privacy, help) are missing.
- **Emails in the owner's words** *(planned)*. Confirmation, invite and reset emails have fixed wording and no logo.
- **Notification texts** *(planned)*. They are fixed and English.
- **Apps under the owner's name** *(planned)*, once the [apps](#desktop-and-mobile-apps) exist: a documented build of each with the owner's app name, icon and server address built in.

### It is a base to build on

- **Sign-in through the owner's identity provider** *(planned)*. OIDC and LDAP as plugin sign-in providers, a new 1.x plugin interface.
- **A metrics endpoint** *(planned)*. The dashboard draws the server's metrics; an owner's own monitoring has nothing to read. A Prometheus-format endpoint would give it one.
- **Compatibility tooling** *(planned)*: see [API compatibility](#api-compatibility).
- **More viewers than one machine serves** *(planned, after the first release)*. Every conversion runs on the server's own hardware, the store of [qualities made ahead of time](decisions.md#qualities-made-ahead-of-time) is a local folder, and the database is SQLite. Conversion on other machines, a store on object storage or behind a CDN, and a Postgres backend are the three steps.

## Later

- Intro and credit markers.
- Trickplay (thumbnail previews on the scrub bar).
- Offline downloads, including a cached UI build in the shells. A [role permission](decisions.md#roles-and-permissions) turns them on or off.
- Watch-together (SyncPlay-style).
- Live TV and DVR.
- Music (libraries, square cards and views) and books.
- tvOS (own repo) and Roku (own repo, if ever).
- Bare-metal packaging for Linux: systemd unit, tarball, Arch PKGBUILD, then Deb and RPM.
- A pinned ffmpeg build with every hardware backend.
- An optional Jellyfin compatibility layer.

## Demo server and scripted screenshots

A public demo is the ordinary server with [visitors](decisions.md#demo-visitors), [qualities made ahead of time](decisions.md#qualities-made-ahead-of-time), [a total rate for remote streams](decisions.md#a-total-rate-for-remote-streams) and [conversion turned off](decisions.md#transcode-slots). It [follows `main`](decisions.md#the-demo-follows-main), and the README's images are [made from its library](decisions.md#readme-screenshots-are-made-by-a-script). Those decisions are the spec; the library's list and what is left out of it are in [`dev/demo/README.md`](../dev/demo/README.md).

**Built:** demo visitors, the library's list and build script, the update script with its nightly timer, and the `:edge` image a demo follows.

**Not yet:**
- **The screenshot command** *(planned)* (`dev/truckbed`, `docs/screenshots/`, `README.md`): `dev/truckbed screenshots` builds the library with stand-ins, fills a throwaway server and captures the README's images. Two runs in a row stay inside the threshold. It waits until the library's content is settled.
- **The weekly screenshots job** *(planned)*, a workflow of its own, after the screenshot command.
- **The demo's first start** *(planned)*: a demo can go live once a push has published `:edge`. The machine, the reverse proxy, the address and the first sign-in are the maintainer's. Until `prepare` has filled its folder the demo plays files as they are, and a quality pick is refused and says so.

## Open questions

- **Compatibility policy numbers.** Proposed: deprecations last two minor releases or six months, whichever is longer; the UI supports shells one major bridge version old; a header identifies the client's kind and version.
- **Hardware for the Android TV spike:** a low-end Android TV stick.
- **A repository per app?** The Android, Android TV and desktop shells are planned in this repository ([decision](decisions.md#repository-boundaries)), and the apps with a UI of their own get repositories of their own. Proposed: every app in its own repository, shells included, since a shell shares only the bridge with the UI.
- **Android application ID.** It must be chosen before the app's first published build and can't change after it ([decision](decisions.md#android-shell)): a domain the project owns, or the GitHub-based form.
- **Account JS budget class.** The budget script already reports it (40 KB: first-run setup, the signed-out pages besides sign-in, Security, the passkey helper). Decide with the other budgets before a release; budgets are [report-only](decisions.md#size-budgets-are-report-only) until then.
- **Is a list one tab stop?** After selecting a title, a keyboard user tabs through every other card to reach the bulk bar's "Mark watched" (`apps/ui/src/components/BulkBar.tsx`). The bar's place in the tab order waits for this answer, and so does [UI-073](known-issues.md#web-ui-screens-components-css-copy-accessibility).
