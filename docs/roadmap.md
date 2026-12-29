# Roadmap

What's built, what's next, what's still open, and the [known issues](#known-issues). TruckBed is pre-alpha: there are no releases yet. How the pieces work is in [`architecture.md`](architecture.md); the decisions behind them are in [`decisions.md`](decisions.md).

When work changes the status of an area, update this file in the same commit.

## Before the first release

*Proposed list, for the maintainer to edit.* The first tagged release is the server and the web UI. The Android shell, the desktop and TV apps, Intel QSV, the Seerr plugin and further plugin UI extensions wait until after it.

- [ ] **Use it for real:** the release image on a real library for a week, with one TV, one phone and one slow connection. Each "not tried" line under [Open items by feature](#open-items-by-feature) is either tried or moved to after the release, and one real message goes through each kind of notification destination.
- [ ] **Release mechanics:** the tag scheme and a changelog (see [Known issues](#known-issues)).
- [ ] **Compatibility starts at the first tag:** apply the [policy](decisions.md#api-and-bridge-compatibility-policy) from that tag on.
- [ ] **Decide the size budgets** ([open question](#open-questions)).

## Audit: medium findings *(planned)*

What is left of a plan. An audit in December 2026 left medium findings open, of which this plan still holds 1; their full text is kept outside the repository until each is fixed or moved into [Known issues](#known-issues). Most were not checked by hand, so every fix starts by reproducing the finding with a failing test, and one that can't be reproduced is dropped as wrong. Each wave runs in parallel worktrees split by the files they own, is merged and checked on `main`, and deletes its line here.

**Wave 2: what is left of it**
- **The bulk bar after the whole list** (`apps/ui/src/components/BulkBar.tsx`): after selecting a title, a keyboard user tabs through every other card to reach "Mark watched". It waits for a decision on whether a list is one tab stop. UICOMP-021.

**After each wave:** the check on the merged tree, the fixed lines deleted here and under Known issues, and the items of [Before the first release](#before-the-first-release) that the wave finished deleted with them. The audit's low findings are not planned.

## Demo server and scripted screenshots *(planned)*

A plan. A public demo is the ordinary server with [visitors](decisions.md#demo-visitors), [qualities made ahead of time](decisions.md#qualities-made-ahead-of-time), [a total rate for remote streams](decisions.md#a-total-rate-for-remote-streams) and [conversion turned off](decisions.md#transcode-slots). It [follows `main`](decisions.md#the-demo-follows-main), and the README's images are [made from its library](decisions.md#readme-screenshots-are-made-by-a-script). Those decisions are the spec. Each wave runs in parallel worktrees that share no hand-written file, is merged and checked on `main`, and deletes its lines here. Work that changes the API contract merges before the UI work that reads it.

**Wave 2**
- **The screenshot command** (`dev/truckbed`, `docs/screenshots/`, `README.md`): `dev/truckbed screenshots` builds the library with stand-ins, fills a throwaway server and captures the README's images. Two runs in a row stay inside the threshold. It waits until [the library's content](#the-demo-library) is settled.

**CI, by the maintainer** (a workflow is proven only by a push)
- **The weekly screenshots job** (a workflow of its own): after the screenshot command.

**A demo can go live** once a push has published `:edge`. Until `prepare` has filled its folder it plays files as they are and a quality pick is refused and says so. Netflix's HDR Cosmos Laundromat stays out ([why](#the-demo-library)).

**After each wave:** `dev/truckbed codegen` and the check on the merged tree, the *(planned)* marks removed from the decisions the wave built, and its lines deleted here.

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
| [TV apps](#tv-apps) | Android TV spike next; webOS and Tizen on hold |
| [API compatibility](#api-compatibility) | Policy decided; tooling planned |
| [Later](#later) | Planned |
| [Open items by feature](#open-items-by-feature) | Built; each group lists what is still open |

### Foundations

**Done:** Cargo and pnpm workspaces with a host toolchain for day-to-day work and a Docker dev image for the real-tool and browser tests (`dev/truckbed`), the typed settings registry, the event bus, OpenAPI export with a generated TS client and drift check, a synthetic sample-media generator, the release image, and CI on GitHub Actions.

### Library and metadata

**Done:** movie and TV libraries on a generic `items` schema, the scanner and file watcher with periodic rescans, quick scans with a separate pausable index of the files ([decision](decisions.md#scans-are-quick-the-index-is-separate)), vanished files kept for 30 days with their titles hidden ([decision](decisions.md#a-scan-never-deletes-at-once)), ffprobe with keyframe, chapter and commentary detection, local NFO and artwork, TMDB, watch state and resume, next episode, audio and subtitle choices remembered per series, and [default audio and subtitle languages](#default-audio-and-subtitle-languages) per account and role. A wrong match is fixed from a title's page: search the provider, pick the entry, or go back to automatic matching ([decision](decisions.md#fixing-a-wrong-match)).

**Not yet:**
- A better copy that sits beside the old one for a scan is a second title: when the old file goes, its watch state is hidden with it and deleted 30 days later. Merging the two needs versions of a title.
- People data (cast and crew pages, people in the command palette).
- Collections and item deletion (and the bulk actions that need them).

### Accounts and sign-in

**Done:** first-run setup, configurable roles with permissions and per-library access, open sign-up, invites, email confirmation and password reset over SMTP, two-step sign-in (TOTP with recovery codes, passkeys), passwordless passkey sign-in, quick connect, devices and session management.

**Not yet:** the per-role settings that belong to unbuilt features ([roles](decisions.md#roles-and-permissions)).

### Transcoding

**Done:** direct play, remux and transcode with reasons; software (x264), VAAPI (tested on AMD, including an RDNA 4 card with the release image's own Mesa 25.0; Intel tone mapping on the GPU) and NVENC (tested on a Pascal card: decode, scale, tone mapping and encode on the GPU); audio track choice; WebVTT conversion; burn-in of image subtitles and styled ASS; HDR → SDR tone mapping (GPU on Intel and NVIDIA, CPU elsewhere); a file the GPU refuses to decode is decoded on the CPU and still encoded on the GPU.

**Next:** Intel QSV, waiting on test hardware. AMF and VideoToolbox are community-supported until the project has hardware for them.

**Not yet:**
- HDR output for clients that show HDR *(planned)*. A converted video is always 8-bit H.264, so HDR reaches such a client only when the video is copied; it needs a 10-bit encoder (HEVC or AV1).
- Deinterlacing *(planned)*. The scan doesn't read a file's field order and no conversion has a deinterlacer, so DVD rips and interlaced TV recordings show comb lines on movement when they are converted.
- Dolby Vision by profile *(planned)*. Every Dolby Vision file is handled alike. Profile 5 has no HDR10 base layer: copied to an HDR client without Dolby Vision it shows green and purple, and its conversion for SDR clients starts from an unknown transfer.

**Open (hardware backends):**
- Tone-mapped frames pass through system memory between CUDA and OpenCL (stock ffmpeg can't map one to the other). On the test card 4K HDR → 1080p runs at about 5× realtime and 4K → 4K at about 2×, so two 4K HDR conversions at full size won't keep up.
- On the RDNA 4 test card (RX 9070 XT) the release image's drivers decode H.264, HEVC, VP9 and AV1 and encode H.264, HEVC and AV1. Tone mapping runs on the CPU there: the HDR sample's segments took 3.7 to 6.5 s where the SDR ones took 0.5 to 2 s.
- The CPU tone-mapping chain (AMD, software) and the GPU ones disagree on brightness: on the sample with white at 203 nits the CPU chain comes out darker than the original pattern, `tonemap_opencl` close to it. Nobody has compared them on real films.
- The release image starts on the test card and its startup probe passes (about 8 s the first time, 3 s once the driver's cache is filled). Nobody has played anything through it in a browser yet.
- Tested on one Pascal card. Newer generations (B-frames by default, AV1) are untested.
- Of several NVIDIA cards the first is always used; there's no setting to pick one.
- Not run on a graphics card: the burned-in image subtitle graph, tone mapping for clients that show HDR, the capped forced-keyframe expression, the longer GOP when a film's last segment is long, and grouped segments for files with very close keyframes. Their command lines are unit-tested for VAAPI and NVENC only.
- A file the card refuses (4:2:2 video) costs one failed start before the CPU decodes it, on every playback and seek. The scan knows the pixel format, so the first try could be skipped.

### Streaming and adaptive bitrate

**Done:** HLS ladders with lazy per-rendition encoding on one segment timeline, encoder-speed feedback that caps Auto below slow renditions, in-place quality switching, and the Auto fallback from direct play to an adaptive stream ([decision](decisions.md#quality-switching-works-like-youtubes)).

**Open:**
- The Auto fallback hasn't been tried on a real slow network.
- Players that map media time themselves (Safari's own HLS player, mpv, AVPlay) are untested with the 10 s media time offset: when each is first built, check that playback position still starts at 0. Media3 does: checked on an emulator with the shell at the tag `archive/android-shell`.
- Seen once each, not reproduced: a "Couldn't start playback" before the quality menu appeared, and an end-to-end run where one sample movie was missing from the library. Treat a repeat as a real bug; `dev/scripts/ui-e2e.sh` keeps the server log of a failed run in `dev/state/e2e-server-failed.log`.

### Dashboard and settings

**Done:** schema-driven server settings with search, defaults, reset, restart flow, conflict detection, audit log and export/import; My settings; Activity, live logs, devices and the problems indicator; a live event stream; [system metrics](#system-metrics) over time.

**Not yet:** localized setting descriptions (they're server English).

### Web UI, TV mode and touch

**Done:** the UI in [`DESIGN.md`](../DESIGN.md): app shell, browse and details, player, settings, the power-user layer (command palette, shortcuts, multi-select, filter builder, smart views), 10-foot mode with spatial navigation and remote Back keys, touch gestures and bottom sheets, axe and pixel-baseline tests at four screen sizes, and a Chromium 85 smoke test.

**Not yet:**
- Storybook and component-level visual baselines (page-level pixel baselines cover the screens meanwhile).
- Reordering smart views.
- Real-TV profiling of the 10-foot UI.
- On a real remote, check that a held OK key's repeats don't activate the card menu's first item.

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

**Done:** the WebAssembly plugin host with event hooks, metadata providers, scheduled tasks and settings; capability approval; install by upload or plugins folder; the Rust SDK; example plugins (webhook, Wikidata, TheTVDB); the Server → Plugins pages. Reference: [`docs/plugins.md`](plugins.md).

**Built:** [HTTP routes](decisions.md#plugin-routes) under `/api/v1/plugins/{id}/http/…` ([reference](plugins.md#routes)).

**Built** on the routes, with no interface change: [UI extensions](decisions.md#plugin-ui-extensions) ([reference](plugins.md#ui-extensions)). A plugin adds a section of results with actions to search, pages shown in a sandboxed frame with a bridge to its own routes, and, with `plugins.allow_scripts` on and its own approval, scripts that run in the app.

**Open:**
- No end-to-end test loads a real plugin's script or draws a real plugin's search section; both run against faked answers, and the server's side has API tests.
- On a TV the arrows can't leave a plugin page; Back does.
- Other open clients see a plugin's new extensions at their next load or return to the app.

**Later:** auth providers (LDAP, OIDC), installing from repositories with signing, and the Seerr plugin again, in a repository of its own ([decision](decisions.md#the-seerr-plugin)).

### Player and platform interfaces

**Done:** the `Player` and `Platform` interfaces, the versioned shell bridge with its optional members (stream tokens, native subtitles, safe areas, Switch server, picture-in-picture hints), and a fake engine in the tests ([decision](decisions.md#player-and-platform-interfaces)).

### Desktop and mobile apps

**Done:** spikes that settled the stack: [Capacitor for mobile](decisions.md#mobile-shell-capacitor), [Tauri with the web player for desktop](decisions.md#desktop-shell-tauri-with-the-web-player), both loading the UI from the server.

**Android shell** ([decision](decisions.md#android-shell)): out of the tree at the tag `archive/android-shell`, to return after the first release. It has a server picker and Media3 playback, runs on an emulator and has had a first look on one phone.

To settle when it returns:
- **Stuck on a server:** when the stored address answers with something else, the app can be left with no way back to the server picker.
- **Connect anyway** never connects when the server was found through a redirect.
- **Its dev server** starts without sample media and leaves a half-made setup behind.
- **Its build fails without a message** when the host's pnpm made `node_modules`: the container's `pnpm install` wants to remove the folder and has no terminal to ask on.
- **A real device:** hardware decode, HDR, audio focus and Bluetooth, picture-in-picture gestures, rotation and battery use are unchecked.
- **Release builds:** signing, the application ID, the app icon on a device (themed too) and a run of the minified build.
- **CI** doesn't build the APK, and Dependabot doesn't cover the Gradle dependencies.
- **The http:// warning** is tested through the picker's unit tests only, not on screen.
- **Playback:** surround sound (the app reports stereo), timing and styling for subtitles the player draws, and a report when the HDMI or audio output changes (`capabilities` event).
- **Screens:** edge-to-edge outside full screen, zooming a narrower picture to fill the screen, turning by button and then by hand on a real phone, and a tablet check.
- **The app's own views:** translations of the picker, the tab bar's system typeface and late first appearance, and surfaces that stay dark in every theme.

**Next,** after the first release: the Android app, the desktop shell, store work (signing, listings, review requirements, update channels).

**Open:**
- iOS is untested (no Mac).
- Desktop was tested on Linux only; Windows (WebView2) is untested.
- libmpv as an optional desktop engine for a "play the original" mode.

### TV apps

**Next:** an Android TV spike: a WebView shell loading the server UI in 10-foot mode on a mid-range device and a low-end stick (Chromecast HD or Fire TV Lite class), measuring start-up, D-pad latency, scroll frame rate and memory, with Media3 behind `Player` for one title. Fallback: a lighter build (`preact/compat`), then a native Android TV UI in its own repo.

**On hold:** webOS and Tizen shells, their native players and real-TV performance passes, until a webOS 22 or Tizen 6.5 TV is available ([decision](decisions.md#native-tv-players-are-shelved)). Tizen media-key registration and webOS's `disableBackHistoryAPI` come with those shells, through the bridge's `mediaKeys` and `isBackKey`.

### API compatibility

The [policy](decisions.md#api-and-bridge-compatibility-policy) is decided. Still to build: feature flags in `GET /system/info`, a client kind and version header, and a CI check for breaking changes in `openapi.json`, before the first store release at the latest.

### Later

- Intro and credit markers.
- Trickplay (thumbnail previews on the scrub bar).
- Offline downloads, including a cached UI build in the shells. A [role permission](decisions.md#roles-and-permissions) turns them on or off.
- Watch-together (SyncPlay-style).
- Live TV and DVR.
- Music (libraries, square cards and views) and books.
- tvOS (own repo) and Roku (own repo, if ever).
- Postgres backend.
- Bare-metal packaging: systemd unit, tarball, Arch PKGBUILD, then Deb and RPM.
- A pinned ffmpeg build with every hardware backend.
- An optional Jellyfin compatibility layer.

## Open items by feature

What is still open in features that are built: paths nobody has tried, known limits and gaps. How each feature works is in the docs its group links to. When a group's last item is done, delete the group.

### Roles and permissions

[Decision](decisions.md#roles-and-permissions).

- No end-to-end test signs in with a role that only manages plugins.
- A role only invites use shows "0 users" with Delete enabled; the server then refuses the delete.

### Every playback is a session the server knows

[Decision](decisions.md#every-playback-is-a-session).

- With the real hls.js engine, only the end of a title is covered; the other reports are covered through the fake engine's tests.

### Themes

[Decision](decisions.md#themes), `DESIGN.md` §4.2.

- No theme has been looked at on a real TV.
- Pixel baselines cover TruckBed Dark only. The other themes rely on the contrast lint and the accessibility sweep in a light and an animated theme.
- The contrast lint checks token pairs, not every place a color is used: a component that puts text on an unusual surface can still fall short in one theme.
- A user's own choice reaches their other devices at the next load, not live.
- No end-to-end test picks the server's theme on Server → Appearance: the specs share one server, and its theme would change under the others. The API tests cover the save.

### Stream limits and transcode caps

Decisions: [slots](decisions.md#transcode-slots), [local and remote](decisions.md#local-and-remote-networks), [total rate](decisions.md#a-total-rate-for-remote-streams). Settings: [local networks](settings.md#local-networks), [remote bitrate](settings.md#bitrate-limit-for-remote-streams), [total rate](settings.md#total-rate-for-remote-streams), [conversions at once](settings.md#conversions-at-once).

- A graphics-card encoder falling back to software in mid-session is covered by a unit test of the slots only, not on a real card.
- The two API tests that start playbacks at once use a stand-in ffmpeg script and run on Unix only.
- A file whose bitrate isn't known is not converted for the remote limit, as for the client's own limit.
- With conversion off (a cap of 0), a file that has to be repackaged is refused with `conversion_off` until the scan has indexed its keyframes: without the index its video would be converted. The answer says the choice needs conversion, not that the file isn't ready yet.
- A cap of 0 is tested with the software encoder and stand-in ffmpeg scripts, not on a real card.
- The total rate hasn't been tried with real players. Expected, not measured: players with full buffers pause, the others see more than their lasting share, and Auto steps up and down for a while.
- Under the total rate a share is a response's, not a playback's: a client with several requests at once gets several until its own meter holds it.
- One stream alone gets less than a total above about 500 Mbit/s (618 of 1000 measured): the timer ticks in milliseconds. Several together reach it.
- A stream whose playback has ended (a request that was waiting for its segment) passes the total's meter alone, a local one too.
- A start refused for the total rate is logged as an error, as every 503 is.
- The quality menu offers choices a server that converts no video refuses: nothing tells the player beforehand. The pick is refused, put back and explained.

### Hardware codec switches

[Decision](decisions.md#hardware-codec-switches), [settings](settings.md#codecs-on-the-graphics-card), `DESIGN.md` §11.

- On an Intel card, HEVC or VP9 HDR whose decoding is off is tone-mapped on the CPU without the 4K cap the CPU chain gets elsewhere (the cap looks at the card's tone mapping, not the source's decoder).
- The NVENC side is covered by argument tests only: `dev/hwtest nvenc` runs the decode-off pass, but nobody has run it on an NVIDIA card yet. The VAAPI pass ran on an AMD card.
- No end-to-end test saves a switch through the real server: the specs share one server, and a saved transcoding setting would mark it "restart required" for all of them. The spec answers the save itself; the server tests cover the real one.
- With every switch disabled (no card), settings search opens the page with nothing focused.

### Watch history and statistics

[Decision](decisions.md#watch-history-and-statistics).

- Playing time counts from the player's reports while it says it's playing. A playback started at 0:00 reports nothing until its first 10-second report, so up to 10 seconds of it aren't counted.
- The bitrate is what the server meant to send (the file's bitrate, or the encoder's targets for the best rendition), not what the player pulled: a player that switched to a lower rendition counts at the top one.
- A history cleared while a playback runs doesn't get that playback back: its entry stays removed.
- No end-to-end test plays long enough for the default threshold: the e2e server sets it to 0 (`dev/scripts/ui-e2e.sh`). The API tests cover the threshold with a test clock.
- Not tried on a TV.

### Default audio and subtitle languages

[Decision](decisions.md#default-audio-and-subtitle-languages), `DESIGN.md` §8, §11.

- The settings offer about 50 common languages; a file tagged with another one (`isl` is in, `fil` isn't) can't be asked for.
- The subtitle mode "only when the audio isn't in the subtitle language" is decided once, at the start: changing the audio in the player doesn't turn subtitles on or off.
- The player test covers one sample (German audio, Spanish sidecar subtitles); the samples have no forced or hearing-impaired tracks, so those rules are covered by the unit tests only.
- An account's own change reaches its other open devices at their next load, not live.
- A change to a role's default languages reaches its accounts' open clients at their next load or reconnect, not live: the client doesn't refetch the account on `role_updated`.

### Session control and messages

[Decision](decisions.md#messages-to-players), `DESIGN.md` §8, §10.

- Messages live in memory with the playback: a restart drops the ones not delivered yet.
- The player opens a live feed of its own (the app shell's isn't mounted under it). A message sent while that feed reconnects comes with the next timed report, up to 10 seconds later.
- No end-to-end test messages everyone watching or saves the two settings: the specs share one server. The API tests cover them; the e2e spec fakes the paused-timeout answer and the server's last event.
- Not tried on a TV with a remote.

### Playlists

[Decision](decisions.md#playlists), `DESIGN.md` §5.1, §6.4, §6.6, §8.

- A playlist's page loads every entry at once (up to 5000); the list is virtualized, but the answer isn't paged.
- The add-to picker lists every playlist (up to 500) without virtualizing them.
- A single season can only be added through the API: seasons have no card or details page of their own, and the series page has no Add to playlist for one season.
- No live updates: a playlist changed on another device shows the change at the next refetch (focus, reconnect), not at once.
- The player shows no "2 of 12" or list of what's queued, and has no previous entry.
- The autoplay setting's wording ("Play the next episode automatically") covers a playlist's next entry too, without saying so.
- Dragging is tested with a mouse only; touch dragging and the remote's Move up/Move down are untested on real devices.

### System metrics

[Decision](decisions.md#system-metrics), [settings](settings.md#system-metrics), `DESIGN.md` §6 and §11.

- Intel graphics cards aren't measured *(planned)*: the section says so instead of drawing a graph.
- NVML is untested on an NVIDIA card: unit tests cover only how its figures become a sample. The AMD reader ran against a real card's sysfs files in the dev container.
- Processor and memory are only measured on Linux; Windows and macOS report them as not measured. Under cgroup v1 the machine's figures are shown, not the container's.
- On kernels whose amdgpu driver wakes the card to read `gpu_busy_percent`, sampling keeps a runtime-suspended card awake.
- No end-to-end test saves a metrics setting through the real server (they need a restart, and the specs share one server); the server tests cover saving them.
- A point's peak is the highest 5-minute average once samples are older than a day; shorter spikes are averaged away.
- A page that refetches right as a batch is written can miss that batch's samples for one refetch.

### Notifications

[Decision](decisions.md#notifications-are-built-in), [webhook body and delivery](settings.md#notification-webhooks), `DESIGN.md` §11.

- No destination kind has been tried against the real service; the tests use local fakes (wiremock, the in-memory mailer) and check the exact requests.
- A destination's delivery problem lives in memory: a restart forgets it until the next notification fails again.
- Notifications still queued when the server stops are dropped; deliveries in flight get 3 seconds.
- Telegram and Discord messages are plain text, without links to the title on the server.
- The texts are server English; they aren't translated with the UI.
- The burst guard and the retry delays are fixed in code, not settings.
- The sign-in lockout notification names the typed name and the address, not which of them (name, address or account) hit the limit.

### Library browsing and Continue watching

[Decision](decisions.md#library-sorting-grouping-and-continue-watching), `DESIGN.md` §6.4, §10.

- The Continue watching settings are covered by API tests only: saving them in the end-to-end suite would change Home for every spec sharing its server.
- Genres group without regard to the case of ASCII letters only, and sort by their bytes after that, so an accented first letter ("Épouvante") sorts after Z.
- Sort by resolution, like sort by size, works out every title's files on each page request: about 45 ms per page for 3,000 titles. A very large library may want the value stored per title.
- Group headings scroll with the page; they don't stick under the top bar.
- Cards show the year under the title whatever the sort, also when sorted by release date or resolution.

### Branding

[Decision](decisions.md#branding), `DESIGN.md` §5.1 and §11.

- The page's built-in title shows "TruckBed" until the app has loaded.
- No end-to-end test uploads a real logo; the upload is covered by the API tests and the UI by faked answers.
- TruckBed's own mark (`DESIGN.md` §5.1) has been looked at in TruckBed Dark only: not in a light or an animated theme, where the truck's white fills and black outlines sit on other backgrounds.
- First-run setup hasn't been looked at with the whole mark, and no pixel baseline covers it or the signed-out pages; the branding spec checks the mark's size and shape on one signed-out page.
- The README's logo is one file for light and dark pages: its name is white letters with a black outline, where the drawing has plain black letters. The letters are outlines made from Adwaita Sans, compared with the drawing by eye.

### The demo library

[Decision](decisions.md#the-demo-library). The list is `dev/demo/sources.tsv`, the script `dev/demo/build-library.sh`, the credits [`dev/demo/CREDITS.md`](../dev/demo/CREDITS.md); the demo's compose file and settings are in `docker/demo/`.

Reported by the agent that built the list. Checked again afterwards: every checksum, the video host's label for the seven films whose license is read there, and the license text in Netflix's folder and the format of its file.

- The studio's own site, unlike its video host, turns AI agents away in its `robots.txt`. The maintainer has read its terms page, which puts what the site holds under CC BY 4.0 unless it says otherwise: that is the license of the artwork and of The Daily Dweebs. The pages of Coffee Run, Spring and Wing It! were read by an agent only, and are said to state CC BY 4.0 too. The script fetches 21 artwork files from the site.
- Six films are left out, with their artwork and NFO files, until the maintainer has read their licenses:
  - Elephants Dream: CC BY 2.5 is from Wikimedia Commons, which is said to point at extra terms for screening and broadcasting.
  - Glass Half and Sprite Fright: their pages say 3.0 and 1.0, their credits 4.0.
  - Meridian: its own credits say all rights reserved, beside the CC BY 4.0 text in its folder. No artwork of it was found under a stated license.
  - Llama Drama: only a third party's upload at archive.org has the file. It states CC BY 3.0, as the film does.
  - Gran Dillama: labeled share-alike on Wikimedia Commons, CC BY 3.0 in its own end credits.
- Caminandes is a series of one episode, Llamigos, until the other two return.
- Singularity is left out: its project page is said to state CC BY 4.0, and the studio's video host labels it share-alike with downloads off.
- Netflix's HDR Cosmos Laundromat can't be shown as HDR as its file is, and making qualities ahead of time would treat it as ordinary video. The maintainer wants it and Meridian in real HDR and will look for other sources; until then the list keeps its row, and `--films` leaves it out unless `--all` is given.
- No subtitles: Sintel's are on the site that turns agents away. Of the films left out, Sprite Fright's captions state no license, and the dev image's ffmpeg reads nothing from Meridian's EBU STL files.
- The credit lines of Big Buck Bunny, Cosmos Laundromat, Hero, The Daily Dweebs and Caminandes were put together from the films' credits, not taken from a wording their makers ask for.
- Hero is 720p, the most the video host offers, and Big Buck Bunny is the 60 fps version: its 24 fps one stops at 720p.
- A wrong checksum, a missing tool and an interrupted fetch were tried by hand; `dev/demo/test-build-library.sh` runs only the paths of `--prune`.
- A run without `--prune` into a folder of somebody's own films puts the list's files beside them, and a later run with `--prune` then takes the folder for the script's and removes the others.
- No container has been started from the demo's compose file, and the proxy range in `docker/demo/local.env.example` is Docker's usual one, not tried behind a proxy.

### Demo visitors

Decisions: [visitors](decisions.md#demo-visitors), [what a visitor may read and change](decisions.md#what-a-demo-visitor-may-read-and-change). Setting: [demo mode](settings.md#demo-mode). Both halves are built.

- Read in the code, not run: a visitor whose place is taken while a playback of theirs is still registered has it ended after the account is gone, so its history entry fails to save and is logged.
- A visitor's open live feed ends up to 5 s after the demo is switched off; every other request is refused at once.
- Not run: the demo's compose file with visitors entering; a real TV, Safari, Firefox or a real phone as a visitor; and the web player against a real server that refuses with `conversion_off` or `remote_rate_limit` (the browser tests fake both answers).
- In Activity every visitor is named "Visitor": nothing tells an owner two of them apart but the device and the address.

### The demo's update

Decision: [the demo follows `main`](decisions.md#the-demo-follows-main). Built: `docker/demo/update.sh`, its nightly timer, and a test of its paths against stand-ins for Docker, git and curl. The `edge` job in CI publishes the image it pulls.

- The `edge` job has never run: a workflow is proven only by a push. After the first push that passes, `docker buildx imagetools inspect ghcr.io/foreverfreed/truckbed:edge` has to show that commit as the image's revision, and the package has to be public for a machine to pull it without signing in.
- Never run against a real registry, Docker's own commands or systemd. Only its visit ran against a real server.
- When the last film of a library is taken off the list, its titles stay listed, unplayable, and their qualities stay: a scan and `prepare --prune` both take a folder without videos for one that isn't there, and every update after it ends with status 1 once its visit has passed. Until that is built, such a library is deleted from the dashboard.
- An update that fails between the removal and the swap leaves the server that runs listing films whose files are gone, until the next run.
- After an image is put back, the library folder holds the new list's films only. The put-back fetches nothing: `hold` says how to bring the others back.
- A server that can't list its libraries as it starts logs that and starts without the scan; the update's visit then finds nothing to wait for.
- Only a real run shows: whether `docker image inspect` takes a container's image as that Docker names it (if not, every run stops before the pull); whether stopping a run also ends its `prepare` container; whether the wait for a healthy server is long enough for a long change to the database; what the timer does at a boot.
- The script's user has to own the database, so its id is the compose file's `PUID`. Other ids weren't tried.
- The images of updates that failed or never swapped are never removed.
- A cut-off update is finished by the next run, which is the next night's: the timer doesn't start at a boot. Cut off while the image before was being put back, the demo is down until then.
- An update finished late that then fails its visit puts the database back as it was at the swap.

### Qualities made ahead of time

Decision: [qualities made ahead of time](decisions.md#qualities-made-ahead-of-time). Setting: [qualities made ahead of time](settings.md#qualities-made-ahead-of-time). Built: the store, the setting, `truckbed-server prepare`, playing from the store, and Activity's and the player's words for it.

- A making whose process is killed leaves its folder behind under a temporary name (`.<name>.<random>.making`). Nothing serves it; the next `prepare` and `prepare --prune` remove it. Two `prepare` runs at once would remove each other's: nothing stops a second one.
- Two files with the same name and size share a folder in the store.
- A store emptied under a running playback: that playback's requests fail until it is started again. A segment deleted by hand answers 404, since the lookup reads the manifest and the init segment only.
- The two ffmpeg builds tried (7.1 and 9.1) read different keyframe times from the same sample, so its copy was planned at 10448 and 10427 ms. A store made with one build may not match a server on the other. The cause wasn't looked into.
- Sound tracks of an MPEG-TS source: two encoder runs wrote init segments that differ in 8 bytes of the sound track's description. Not decoded; the tests compare tracks, not bytes.
- Only libx264 and stand-in scripts have made a rendition. No graphics card has.
- Not measured: how long a prepared playback takes to start, and sizes for films with several audio tracks, image subtitles, HDR or 4K. Two films with one audio track each were made: about 15 to 16 GB an hour, in about 1.4 times their length. A dry run over the demo library gives 55 GB as the most its 18 files can take; the two films came to about half of theirs.
- Near-twin qualities: a quality picked from the menu caps the whole stream's bitrate, so its video is made once per sound beside it (7360k, 7808k and 8000k for one 1080p picture). Four of a one-audio film's 20 folders are its top picture, and making each picture once would about halve that film's store. Making the video apart from its sound would cut the store most.
- The list of requests (`crates/server/src/prepare-shapes.json`) holds Chromium and Chromium 85 as captured, and Firefox and Safari as read from the detection code. The captured Chromium 85 has no H.264 or AAC, which a television with that engine has: no entry describes one. A browser outside the list is refused where conversion is off, and the log names what it looked for.
- Nothing holds the list's capability values equal to what the web player detects in each browser: a change to `detectCapabilities` is captured into the list by hand.
- The player's line for how a title plays follows the stream's top quality. On a server that also converts, it says "ahead of time" while a lower quality that isn't in the store converts live.
- `prepare` wasn't run for HDR, 4K, HEVC or AV1 sources, on another machine than the server's, or with a remote bitrate limit set (the variants for remote playbacks have no test).
- The demo's `prepare` service in `docker/demo/compose.yaml` was never started. It mounts the settings read-only, which the image's entrypoint may not accept for a user other than 1000.

## Open questions

- **Compatibility policy numbers.** Proposed: deprecations last two minor releases or six months, whichever is longer; the UI supports shells one major bridge version old; a header identifies the client's kind and version.
- **Hardware for the Android TV spike:** a low-end Android TV stick.
- **Android application ID.** It must be chosen before the app's first published build and can't change after it ([decision](decisions.md#android-shell)): a domain the project owns, or the GitHub-based form.
- **Account JS budget class.** The budget script already reports it (40 KB: first-run setup, the signed-out pages besides sign-in, Security, the passkey helper). Decide with the other budgets before a release; budgets are [report-only](decisions.md#size-budgets-are-report-only) until then.

## Maintainer tasks

- [ ] A better social preview image for the repository (a GitHub setting); one is in place.
- [ ] **The demo library's licenses:** six films are [left out of the list](#the-demo-library) until the maintainer has read their licenses.
- [ ] **The demo's first start** *(planned)*: the machine, the reverse proxy, the address and the first sign-in are the maintainer's, once the [demo plan](#demo-server-and-scripted-screenshots-planned) has a demo that can go live.

## Known issues

Problems found by a review of the whole repository in December 2026 and still present, each checked against the code afterwards. They aren't blockers for going public. An ID is only a handle for commits and discussion; each entry says what's wrong and what to do. When one is fixed, delete its line in the same commit.

### Server (Rust crates and the plugin API)

**Smaller**
- **RUST-075** (`crates/transcode`). Reproduced and left: HEVC with parameter sets inside the stream is tagged `hvc1` with them left in. Removing them breaks files whose sets change midway, and ffmpeg 9.1 removes them by itself for MPEG-TS input: try such a file before an ffmpeg upgrade. No player is known to fail; Apple devices weren't tried. Without the last frame's time, a file whose sound or subtitles run over 6 s past the video can still list a segment that is never made.
- **RUST-077** (`crates/settings/src/lib.rs`, `crates/server/src/startup.rs`). Reported while fixing, not re-checked: a plugin's text setting that looks like a number still arrives from the environment as a number; two servers that share only a custom `transcoding.transcode_dir` aren't noticed; the sign-in throttle keeps a typed name of any length for a minute.
- **RUST-085** (`crates/db/src/items.rs`). `DESIGN.md` §15 asks for locale-aware sorting; the server sorts by a key with accents removed and only English articles dropped.
- **RUST-089** (`crates/api/src/routes/settings.rs`). Read in the code, not run: saving a settings section and an import write the file first; a client that goes away right then can leave the change out of the history and out of the running server, as a plugin's settings save did.
- **RUST-090** (`crates/api/src/routes/plugins.rs`, `crates/settings`). Reported while fixing, not re-checked: a plugin's settings page still answers 400 `invalid_settings` for a broken config file, where the settings routes answer 500 `config_unreadable`; where the file is broken is read out of the settings crate's error text; the "unknown field" wording is written twice (`crates/api/src/extract.rs`, `crates/api/src/routes/settings.rs`); and the problems list says nothing of a broken config file.
- **RUST-091** (`crates/library/src/scan.rs`). Seen in a probe, not re-checked: a link directly in a library's folder to a folder that can't be opened makes the whole library count as unreadable. walkdir gives that error no path and depth 1, which `is_of_root` takes for the folder's own. Tell the two apart (the link can be looked at by itself), with a test beside `links_are_followed_and_a_dangling_one_costs_only_itself`.
- **RUST-092** (`crates/plugin-host/src/lib.rs`). Reported while fixing, not re-checked: a metadata lookup that is stopped because the plugin's settings were saved, or it was turned on again, counts as failed for its title, which then waits an hour instead of being tried at the next scan. Leave a stopped lookup's title due at once.

### Web UI logic (API hooks, player, platform, tooling)

**Smaller**
- **TS-048** (`apps/ui/src/components/Boundary.tsx`). Reported while fixing, not re-checked: a deferred piece that failed to load stays missing until the page is reloaded. Try the import again when the piece is next needed.
- **TS-043** (`apps/ui/src/api/playback.ts`). `reportProgress` and `stopPlayback` call the typed client without `call()`, and `waitForRestart` (`api/live.ts`) and `playerEvents.ts` fetch `/health` themselves, beside the two fetches in `api/connection.ts`, so their failures skip the shared error and reachability handling. Route them through `call()` or one health helper, keeping `keepalive` where the page is closing.

### Web UI screens (components, CSS, copy, accessibility)

**Smaller**
- **UI-066** (`apps/ui/src/components/AddToPlaylist.tsx`, `apps/ui/src/App.tsx`, `apps/ui/src/components/SignInMethods.tsx`). Reported while fixing, not re-checked: when the answer to "create playlist" itself is lost, Create and add tried again still makes a second playlist; it needs one request that creates and fills, or a key the server recognizes a repeat by. The screen stays blank while the player's own code loads. Two calls in the sign-in methods and the test email put their messages in per-call `mutate` callbacks, which are dropped when the page is left.
- **UI-033** (`apps/ui/src/routes/Player.tsx`). `PlayerView` (about 800 lines) still holds session start, the progress reports, the ended-session handling, keys and subtitle timing; the menus, overlays, engine and reconnect handling are their own modules. A reports hook needs an Effect Event across the hook boundary, which `react-hooks/rules-of-hooks` refuses: find a shape that passes the lint without mirrored refs, then extract the session and report logic.
- **UI-069** (`apps/ui/index.html`, `apps/ui/vite.config.ts`). `DESIGN.md` §16 says fonts are preloaded; neither file preloads one.
- **UI-070** (`apps/ui/src/api/client.ts`). `DESIGN.md` §17 asks that an action interrupted by an expired session is kept and resumed after signing in again; nothing resumes it.
- **UI-071** (`apps/ui/src/components/Dialog.tsx`). `DESIGN.md` §6.7 asks for a typed confirmation before irreversible server-wide actions; no dialog uses one.
- **UI-073** (`apps/ui/src/components/BulkBar.tsx`). Reported while fixing, not re-checked: the selection bar covers the card that has the focus after arrowing down (by 112 px on a phone, 60 on a tablet, 48 on a desktop), against `DESIGN.md` §13. Fix it together with the bar's tab order, which waits for a decision.
- **UI-074** (`apps/ui/src/styles/base.css`). Reported while fixing, not re-checked: tabbing into the top bar on a scrolled page scrolls the page up (on a desktop from 600 px to 144), probably through the page's top scroll padding. Try a scroll margin on the page's content, as the save bar's form has.
- **UI-075** (`apps/ui/src/routes/Player.tsx`). Reported while fixing, not re-checked: a finger doesn't extend the controls' 3 seconds, so they can fade during a long drag on the seek bar; and when an error appears while they are hidden, the top bar stays hidden until the next input (the error has a Back of its own).
- **UI-082** (`apps/ui/src/player`). Reported while fixing, not re-checked: when a lower quality is refused on a full server (503), the player stood still for about 26 s before it went back to the repackaged quality. Read what the engine does with a refused quality first.
- **UI-084** (`apps/ui/src/lib/returnFocus.ts`). Read in the code, not run: when a dialog closes and its opener is gone, focus goes to where the opener was when the dialog opened, not where it would be now. Measure from what is there, as the recovery in `apps/ui/src/lib/spatialNav.ts` does.
- **UI-085** (`apps/ui/src/routes/Library.tsx`, `apps/ui/src/routes/settings/MySettings.tsx`, `apps/ui/src/routes/Login.tsx`). Read in the code, not run: the bulk bar, the filter builder, the smart view dialog and the change-password dialog replace the page with the reload error when their code can't be loaded; host them in `Requested`. The sign-in page's passkey code that can't be loaded shows the general error, without Reload.
- **UI-086** (`apps/ui/src/components/AppShell.tsx`). Read in the code, not run: a stream that starts moves the top bar's problems button, also from under a press. `DESIGN.md` §5.1 holds a place for code that arrives late, not for data that does.
- **UI-087** (`apps/ui/src/components/DataTable.tsx`). A table's "Columns" button goes out of view as its menu adds columns (on Server → Activity after four at lg, three on a TV, two at md, as reported while fixing; the last line of "the columns menu stays on screen" in `apps/ui/tests/activity.spec.ts` asserts it). The open menu stays on screen, but once it is closed the button is only reached by scrolling the table sideways. Keep the button at the table's visible edge.

**Polish**
- **UI-026** (`apps/ui/eslint.config.js`). The UI has no formatter, so mis-indented blocks and uneven wrapping come back. Choose one (and its line width: the code wraps at about 170 columns today), reformat once, and run its check in the UI lint.

### Tests, build and CI

**Smaller**
- **TB-027** (`apps/ui/scripts/check-budget.mjs`). The header of `check-budget.mjs` still calls the account JS class "PROPOSED, pending a decision" although the script reports it like the others; settle the open question in `docs/roadmap.md` and drop the wording.
- **TB-047** (`apps/ui/tests`). `marks.spec.ts`, `dialog-focus.spec.ts` and `chromium85.cjs` still name what they create by the millisecond alone, and `themes.ts` keeps its own copy of `unique` (`tests/unique.ts`).
- **TB-044** (`.github/workflows/ci.yml`). The docs-only job, image publishing and the job that holds a version tag to the code's version have never run: each is proven only by the first docs-only push or version tag that starts it.
- **TB-050** (`crates/api/src/images.rs`). `requests_for_one_copy_share_a_run` failed once on a busy machine (two runs where one was expected) and passed ten reruns: it counts on 1,000 `yield_now` calls being enough for the second request to arrive.
- **TB-051** (`apps/ui/tests/ui.spec.ts`, `apps/ui/tests/settings-areas.spec.ts`). Two kinds of browser test come close to their 30 s on a hosted runner. The `admin-users` screen audits a list of every account the run has made by then: 19 s at the TV tier, and each test that makes an account adds to it. The `settings-areas` cases take 19 to 23 s at any tier.
- **TB-036** (`.github/workflows/ci.yml`). The `image` job pushes the multi-arch image on a `v*` tag, but asks for no SBOM, provenance or signature, and nothing creates a GitHub release. Turn on provenance and SBOM and add the release step, once the tag scheme and signing are decided. Its `docker/metadata-action` tags and labels haven't run yet: check them on the first tag push.

**Tooling to consider**
- `cargo-machete` in the check, so an unused crate dependency fails it instead of waiting for a review (knip already does this for the UI). It needs the tool in `dev/Dockerfile`.

### Documentation

**Smaller**
- **DOC-004** (`README.md`). The repo has no CHANGELOG.md. Start one (Keep a Changelog format) at the first tagged release.

### Not reviewed yet

The review read some parts only in passing, or not at all:
- **Server:** the request and response types (`crates/api/src/dto.rs`), the security, invites, series, smart-view and email routes, the playback decision, ladder, HLS and MP4 code in `crates/transcode`, the TMDB, NFO and local-artwork code in `crates/metadata`, several `crates/db` modules, and `crates/plugin-host/src/settings.rs`.
- **Plugins:** the example plugins and the test plugin in `plugin-api/` weren't read.
- **Unit tests:** the test modules inside the crates were only sampled.
- **Web UI:** the admin libraries, invites, test email, folder picker, plugin and Activity pages, the sign-up, password and setup flows, Security, and the filter builder were read quickly, without running the app.
