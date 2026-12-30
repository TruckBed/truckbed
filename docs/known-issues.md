# Known issues

Defects, limits and untried paths that are known: what a review of the whole repository found, what is still open in features that are built, and what that review didn't read.
An ID is only a handle for commits and discussion. An entry is deleted in the commit that fixes it, never ticked or marked fixed.
Plans and status are in [`roadmap.md`](roadmap.md).

## Review findings

### Server (Rust crates and the plugin API)

**Smaller**
- **RUST-075** (`crates/transcode`). Reproduced and left: HEVC with parameter sets inside the stream is tagged `hvc1` with them left in. Removing them breaks files whose sets change midway, and ffmpeg 9.1 removes them by itself for MPEG-TS input: try such a file before an ffmpeg upgrade. No player is known to fail; Apple devices weren't tried. Without the last frame's time, a file whose sound or subtitles run over 6 s past the video can still list a segment that is never made.
- **RUST-077** (`crates/settings/src/lib.rs`, `crates/server/src/startup.rs`). Unconfirmed: a plugin's text setting that looks like a number still arrives from the environment as a number; two servers that share only a custom `transcoding.transcode_dir` aren't noticed; the sign-in throttle keeps a typed name of any length for a minute.
- **RUST-085** (`crates/db/src/items.rs`). `DESIGN.md` §15 asks for locale-aware sorting; the server sorts by a key with accents removed and only English articles dropped. Decided: real per-language collation on the server ([decision](decisions.md#library-sorting-grouping-and-continue-watching)); not designed yet.
- **RUST-089** (`crates/api/src/routes/settings.rs`). Read in the code, not run: saving a settings section and an import write the file first; a client that goes away right then can leave the change out of the history and out of the running server, as a plugin's settings save did.
- **RUST-090** (`crates/api/src/routes/plugins.rs`, `crates/settings`). Unconfirmed: a plugin's settings page still answers 400 `invalid_settings` for a broken config file, where the settings routes answer 500 `config_unreadable`; where the file is broken is read out of the settings crate's error text; the "unknown field" wording is written twice (`crates/api/src/extract.rs`, `crates/api/src/routes/settings.rs`); and the problems list says nothing of a broken config file.
- **RUST-091** (`crates/library/src/scan.rs`). Unconfirmed: a link directly in a library's folder to a folder that can't be opened makes the whole library count as unreadable. walkdir gives that error no path and depth 1, which `is_of_root` takes for the folder's own. Tell the two apart (the link can be looked at by itself), with a test beside `links_are_followed_and_a_dangling_one_costs_only_itself`.
- **RUST-092** (`crates/plugin-host/src/lib.rs`). Unconfirmed: a metadata lookup that is stopped because the plugin's settings were saved, or it was turned on again, counts as failed for its title, which then waits an hour instead of being tried at the next scan. Leave a stopped lookup's title due at once.

### Web UI logic (API hooks, player, platform, tooling)

**Smaller**
- **TS-048** (`apps/ui/src/components/Boundary.tsx`). Unconfirmed: a deferred piece that failed to load stays missing until the page is reloaded. Try the import again when the piece is next needed.
- **TS-043** (`apps/ui/src/api/playback.ts`). `reportProgress` and `stopPlayback` call the typed client without `call()`, and `waitForRestart` (`api/live.ts`) and `playerEvents.ts` fetch `/health` themselves, beside the two fetches in `api/connection.ts`, so their failures skip the shared error and reachability handling. Route them through `call()` or one health helper, keeping `keepalive` where the page is closing.

### Web UI screens (components, CSS, copy, accessibility)

**Smaller**
- **UI-066** (`apps/ui/src/components/AddToPlaylist.tsx`, `apps/ui/src/App.tsx`, `apps/ui/src/components/SignInMethods.tsx`). Unconfirmed: when the answer to "create playlist" itself is lost, Create and add tried again still makes a second playlist; it needs one request that creates and fills, or a key the server recognizes a repeat by. The screen stays blank while the player's own code loads. Two calls in the sign-in methods and the test email put their messages in per-call `mutate` callbacks, which are dropped when the page is left.
- **UI-033** (`apps/ui/src/routes/Player.tsx`). `PlayerView` (about 800 lines) still holds session start, the progress reports, the ended-session handling, keys and subtitle timing; the menus, overlays, engine and reconnect handling are their own modules. A reports hook needs an Effect Event across the hook boundary, which `react-hooks/rules-of-hooks` refuses: find a shape that passes the lint without mirrored refs, then extract the session and report logic.
- **UI-069** (`apps/ui/index.html`, `apps/ui/vite.config.ts`). `DESIGN.md` §16 says fonts are preloaded; neither file preloads one.
- **UI-070** (`apps/ui/src/api/client.ts`). `DESIGN.md` §17 asks that an action interrupted by an expired session is kept and resumed after signing in again; nothing resumes it.
- **UI-071** (`apps/ui/src/components/Dialog.tsx`). `DESIGN.md` §6.7 keeps typed confirmation for irreversible server-wide actions; no dialog uses one. Decided: deleting a library asks for its name, and nothing else does ([decision](decisions.md#deleting-a-library-asks-for-its-name)); not built.
- **UI-073** (`apps/ui/src/components/BulkBar.tsx`). Unconfirmed: the selection bar covers the card that has the focus after arrowing down (by 112 px on a phone, 60 on a tablet, 48 on a desktop), against `DESIGN.md` §13. Fix it together with the bar's tab order, which waits for a decision.
- **UI-074** (`apps/ui/src/styles/base.css`). Unconfirmed: tabbing into the top bar on a scrolled page scrolls the page up (on a desktop from 600 px to 144), probably through the page's top scroll padding. Try a scroll margin on the page's content, as the save bar's form has.
- **UI-075** (`apps/ui/src/routes/Player.tsx`). Unconfirmed: a finger doesn't extend the controls' 3 seconds, so they can fade during a long drag on the seek bar; and when an error appears while they are hidden, the top bar stays hidden until the next input (the error has a Back of its own).
- **UI-082** (`apps/ui/src/player`). Unconfirmed: when a lower quality is refused on a full server (503), the player stood still for about 26 s before it went back to the repackaged quality. Read what the engine does with a refused quality first.
- **UI-084** (`apps/ui/src/lib/returnFocus.ts`). Read in the code, not run: when a dialog closes and its opener is gone, focus goes to where the opener was when the dialog opened, not where it would be now. Measure from what is there, as the recovery in `apps/ui/src/lib/spatialNav.ts` does.
- **UI-085** (`apps/ui/src/routes/Library.tsx`, `apps/ui/src/routes/settings/MySettings.tsx`, `apps/ui/src/routes/Login.tsx`). Read in the code, not run: the bulk bar, the filter builder, the smart view dialog and the change-password dialog replace the page with the reload error when their code can't be loaded; host them in `Requested`. The sign-in page's passkey code that can't be loaded shows the general error, without Reload.
- **UI-086** (`apps/ui/src/components/AppShell.tsx`). Read in the code, not run: a stream that starts moves the top bar's problems button, also from under a press. `DESIGN.md` §5.1 holds a place for code that arrives late, not for data that does.
- **UI-087** (`apps/ui/src/components/DataTable.tsx`). A table's "Columns" button goes out of view as its menu adds columns (on Server → Activity after four at lg, three on a TV, two at md, unconfirmed; the last line of "the columns menu stays on screen" in `apps/ui/tests/activity.spec.ts` asserts it). The open menu stays on screen, but once it is closed the button is only reached by scrolling the table sideways. Keep the button at the table's visible edge.
- **UI-088** (`apps/ui/src/i18n/admin.ts`, `crates/server/src/startup.rs`). Unconfirmed: the hint for a server that sees no graphics card, and the startup log, name `--gpus all` alone for NVIDIA. `docker/compose.nvidia.yaml` also sets `NVIDIA_DRIVER_CAPABILITIES=compute,video,utility`, since the toolkit's default leaves out `video`, which the encoder needs. Try `--gpus all` alone on a card, and name the variable in both if the encoder is missing.
- **UI-089** (`apps/ui/src`). The stylesheets reach the long way what the browser floor gives directly (`DESIGN.md` §18.1): aspect ratios from the padding box (`Artwork`, `Grid`, `Home`, `Item`), `:focus` with `:focus:not(:focus-visible)` (8 places), `left`/`right` with a `[dir="rtl"]` override (34 blocks that only flip an offset), physical radii in `Item`, `-start`/`-end` pairs where a shorthand does (76 pairs), `--bg-rgb` channels where `color-mix` does, and the `addListener` and `Intl.DisplayNames` fallbacks. Counted once, not re-checked. A rewrite has to leave the pixel baselines alone, and no spec draws a right-to-left layout, so the offsets and radii would be changed with no test behind them.

**Polish**
- **UI-026** (`apps/ui/eslint.config.js`). The UI has no formatter, so mis-indented blocks and uneven wrapping come back. Choose one (and its line width: the code wraps at about 170 columns today), reformat once, and run its check in the UI lint.

### Tests, build and CI

**Smaller**
- **TB-027** (`apps/ui/scripts/check-budget.mjs`). The header of `check-budget.mjs` still calls the account JS class "PROPOSED, pending a decision" although the script reports it like the others; settle the open question in `docs/roadmap.md` and drop the wording.
- **TB-047** (`apps/ui/tests`). `marks.spec.ts` and `dialog-focus.spec.ts` still name what they create by the millisecond alone, and `themes.ts` keeps its own copy of `unique` (`tests/unique.ts`).
- **TB-044** (`.github/workflows/ci.yml`). The docs-only job, image publishing and the job that holds a version tag to the code's version have never run: each is proven only by the first docs-only push or version tag that starts it.
- **TB-050** (`crates/api/src/images.rs`). `requests_for_one_copy_share_a_run` failed once on a busy machine (two runs where one was expected) and passed ten reruns: it counts on 1,000 `yield_now` calls being enough for the second request to arrive.
- **TB-036** (`.github/workflows/ci.yml`). The `image` job pushes the multi-arch image on a `v*` tag, but asks for no SBOM, provenance or signature, and nothing creates a GitHub release. Turn on provenance and SBOM and add the release step, once the tag scheme and signing are decided. Its `docker/metadata-action` tags and labels haven't run yet: check them on the first tag push.
- **TB-053** (`dev/truckbed`). Unconfirmed: `ui-dev` sends the API's requests to `host.docker.internal:8420`, and `dev/truckbed server` publishes that port on `127.0.0.1` only, which the container's gateway address doesn't reach. Try it without `TRUCKBED_DEV_HOSTNET`.
- **TB-054** (`crates/server/src/main.rs`). The server runs on the first thread the system gives it. A debug build needs more than 1 MiB of stack to build the API's router, so it aborts where `ulimit -s` is 1024; the usual 8192 is enough. Nothing sets the size or says so at startup.
- **TB-056** (`apps/ui/tests/recovery.spec.ts`). On a hosted runner a playback outlived its test once: the account `recovery-engine-tv` still held one after the tier phase, and `demo.alone.spec.ts` counted three playbacks for two. The test is inferred from the account's name; the cause isn't known.
- **TB-057** (`apps/ui/tests/settings.spec.ts`). Unconfirmed: in "non-admins have no Server area" the line that no "Server settings" link shows can't fail, since it looks on `/settings/display`, where no account has that link.
- **TB-058** (`crates/server/tests/cli.rs`). `every_request_shape_plays_from_what_prepare_made` doesn't notice a lower rendition that the store lacks for some request shapes and holds for others: those playbacks offer one quality less. A missing top rendition fails it, and so does a folder no shape reaches.

**Tooling to consider**
- `cargo-machete` in the check, so an unused crate dependency fails it instead of waiting for a review (knip already does this for the UI). It needs the tool in `dev/Dockerfile`.

### Documentation

**Smaller**
- **DOC-004** (`README.md`). The repo has no CHANGELOG.md. Start one (Keep a Changelog format) at the first tagged release.

## Limits and untried paths by feature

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

Decisions: [slots](decisions.md#transcode-slots), [local and remote](decisions.md#local-and-remote-networks), [total rate](decisions.md#a-total-rate-for-remote-streams). Settings: [local networks](https://github.com/TruckBed/truckbed/wiki/Network-and-remote-access#local-networks), [remote bitrate](https://github.com/TruckBed/truckbed/wiki/Network-and-remote-access#bitrate-limit-for-remote-streams), [total rate](https://github.com/TruckBed/truckbed/wiki/Network-and-remote-access#total-rate-for-remote-streams), [conversions at once](https://github.com/TruckBed/truckbed/wiki/Hardware-transcoding#conversions-at-once).

- A graphics-card encoder falling back to software in mid-session is covered by a unit test of the slots only, not on a real card.
- The two API tests that start playbacks at once use a stand-in ffmpeg script.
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

[Decision](decisions.md#hardware-codec-switches), [settings](https://github.com/TruckBed/truckbed/wiki/Hardware-transcoding#codecs-on-the-graphics-card), `DESIGN.md` §11.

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

[Decision](decisions.md#system-metrics), [settings](https://github.com/TruckBed/truckbed/wiki/Monitoring-and-notifications#system-metrics), `DESIGN.md` §6 and §11.

- Intel graphics cards aren't measured *(planned)*: the section says so instead of drawing a graph.
- NVML is untested on an NVIDIA card: unit tests cover only how its figures become a sample. The AMD reader ran against a real card's sysfs files in the dev container.
- Under cgroup v1 the machine's figures are shown, not the container's.
- On kernels whose amdgpu driver wakes the card to read `gpu_busy_percent`, sampling keeps a runtime-suspended card awake.
- No end-to-end test saves a metrics setting through the real server (they need a restart, and the specs share one server); the server tests cover saving them.
- A point's peak is the highest 5-minute average once samples are older than a day; shorter spikes are averaged away.
- A page that refetches right as a batch is written can miss that batch's samples for one refetch.

### Notifications

[Decision](decisions.md#notifications-are-built-in), [webhook body and delivery](https://github.com/TruckBed/truckbed/wiki/Monitoring-and-notifications#notification-webhooks), `DESIGN.md` §11.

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

### Demo visitors

Decisions: [visitors](decisions.md#demo-visitors), [what a visitor may read and change](decisions.md#what-a-demo-visitor-may-read-and-change). Setting: [demo mode](https://github.com/TruckBed/truckbed/wiki/Demo-mode). Both halves are built.

- Read in the code, not run: a visitor whose place is taken while a playback of theirs is still registered has it ended after the account is gone, so its history entry fails to save and is logged.
- A visitor's open live feed ends up to 5 s after the demo is switched off; every other request is refused at once.
- Not run: the demo's compose file with visitors entering; a real TV, Safari, Firefox or a real phone as a visitor; and the web player against a real server that refuses with `conversion_off` or `remote_rate_limit` (the browser tests fake both answers).
- In Activity every visitor is named "Visitor": nothing tells an owner two of them apart but the device and the address.

### The demo's update

Decision: [the demo follows `main`](decisions.md#the-demo-follows-main). Built: `docker/demo/update.sh`, its nightly timer, and a test of its paths against stand-ins for Docker, git and curl. The `edge` job in CI publishes the image it pulls.

- The `edge` job has never run: a workflow is proven only by a push. After the first push that passes, `docker buildx imagetools inspect ghcr.io/truckbed/truckbed:edge` has to show that commit as the image's revision, and the package has to be public for a machine to pull it without signing in.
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

Decision: [qualities made ahead of time](decisions.md#qualities-made-ahead-of-time). Setting: [qualities made ahead of time](https://github.com/TruckBed/truckbed/wiki/Qualities-made-ahead-of-time). Built: the store, the setting, `truckbed-server prepare`, playing from the store, and Activity's and the player's words for it.

- A making whose process is killed leaves its folder behind under a temporary name (`.<name>.<random>.making`). Nothing serves it; the next `prepare` and `prepare --prune` remove it. Two `prepare` runs at once would remove each other's: nothing stops a second one.
- Two files with the same name and size share a folder in the store.
- A store emptied under a running playback: that playback's requests fail until it is started again. A segment deleted by hand answers 404, since the lookup reads the manifest and the init segment only.
- The two ffmpeg builds tried (7.1 and 9.1) read different keyframe times from the same sample, so its copy was planned at 10448 and 10427 ms. A store made with one build may not match a server on the other. The cause wasn't looked into.
- Sound tracks of an MPEG-TS source: two encoder runs wrote init segments that differ in 8 bytes of the sound track's description. Not decoded; the tests compare tracks, not bytes.
- Only libx264 and stand-in scripts have made a rendition. No graphics card has.
- Not measured: how long a prepared playback takes to start, and sizes for films with several audio tracks, image subtitles, HDR or 4K. Two films with one audio track each were made: about 15 to 16 GB an hour, in about 1.4 times their length. A dry run over the demo library gives 55 GB as the most its 18 files can take; the two films came to about half of theirs. All of these are from a list of requests one browser longer than today's, so they are high: on the sample media a dry run gives a film with AAC sound 13 folders where it had 21, and 57% of the room at most. Not measured again.
- Near-twin qualities: a quality picked from the menu caps the whole stream's bitrate, so its video is made once per sound beside it (7360k and 8000k for one 1080p picture with AAC sound). Two of such a film's 13 folders on the sample media are its top picture, and making each picture once would about halve that film's store. Making the video apart from its sound would cut the store most.
- The list of requests (`crates/server/src/prepare-shapes.json`) holds Chromium as captured, and Firefox and Safari as read from the detection code. A browser outside the list is refused where conversion is off, and the log names what it looked for.
- Nothing holds the list's capability values equal to what the web player detects in each browser: a change to `detectCapabilities` is captured into the list by hand.
- The player's line for how a title plays follows the stream's top quality. On a server that also converts, it says "ahead of time" while a lower quality that isn't in the store converts live.
- `prepare` wasn't run for HDR, 4K, HEVC or AV1 sources, on another machine than the server's, or with a remote bitrate limit set (the variants for remote playbacks have no test).
- The demo's `prepare` service in `docker/demo/compose.yaml` was never started. It mounts the settings read-only, which the image's entrypoint may not accept for a user other than 1000.

### Transcoding on graphics cards

- Tone-mapped frames pass through system memory between CUDA and OpenCL (stock ffmpeg can't map one to the other). On the test card 4K HDR → 1080p runs at about 5× realtime and 4K → 4K at about 2×, so two 4K HDR conversions at full size won't keep up.
- On the RDNA 4 test card (RX 9070 XT) the release image's drivers decode H.264, HEVC, VP9 and AV1 and encode H.264, HEVC and AV1. Tone mapping runs on the CPU there: the HDR sample's segments took 3.7 to 6.5 s where the SDR ones took 0.5 to 2 s.
- The CPU tone-mapping chain (AMD, software) and the GPU ones disagree on brightness: on the sample with white at 203 nits the CPU chain comes out darker than the original pattern, `tonemap_opencl` close to it. Nobody has compared them on real films.
- The release image starts on the test card and its startup probe passes (about 8 s the first time, 3 s once the driver's cache is filled). Nobody has played anything through it in a browser yet.
- Tested on one Pascal card. Newer generations (B-frames by default, AV1) are untested.
- Not run on a graphics card: the burned-in image subtitle graph, tone mapping for clients that show HDR, the capped forced-keyframe expression, the longer GOP when a film's last segment is long, and grouped segments for files with very close keyframes. Their command lines are unit-tested for VAAPI and NVENC only.
- A file the card refuses (4:2:2 video) costs one failed start before the CPU decodes it, on every playback and seek. The scan knows the pixel format, so the first try could be skipped.

### Streaming and adaptive bitrate

- The Auto fallback hasn't been tried on a real slow network.
- Players that map media time themselves (Safari's own HLS player, mpv, AVPlay) are untested with the 10 s media time offset: when each is first built, check that playback position still starts at 0. Media3 does: checked on an emulator with the shell at the tag `archive/android-shell`.
- Seen once each, not reproduced: a "Couldn't start playback" before the quality menu appeared, and an end-to-end run where one sample movie was missing from the library. Treat a repeat as a real bug; `dev/scripts/ui-e2e.sh` keeps the server log of a failed run in `dev/state/e2e-server-failed.log`.

### 10-foot mode on a real TV

- On a real remote, check that a held OK key's repeats don't activate the card menu's first item.

### Plugins

- No end-to-end test loads a real plugin's script or draws a real plugin's search section; both run against faked answers, and the server's side has API tests.
- On a TV the arrows can't leave a plugin page; Back does.
- Other open clients see a plugin's new extensions at their next load or return to the app.

### The Android shell

The shell is out of the tree at the tag `archive/android-shell` ([decision](decisions.md#android-shell)). To settle when it returns:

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

### Desktop and mobile apps

- iOS is untested (no Mac).
- Desktop was tested on Linux only; Windows (WebView2) is untested.

## Not reviewed yet

The review read some parts only in passing, or not at all:
- **Server:** the request and response types (`crates/api/src/dto.rs`), the security, invites, series, smart-view and email routes, the playback decision, ladder, HLS and MP4 code in `crates/transcode`, the TMDB, NFO and local-artwork code in `crates/metadata`, several `crates/db` modules, and `crates/plugin-host/src/settings.rs`.
- **Plugins:** the example plugins and the test plugin in `plugin-api/` weren't read.
- **Unit tests:** the test modules inside the crates were only sampled.
- **Web UI:** the admin libraries, invites, test email, folder picker, plugin and Activity pages, the sign-up, password and setup flows, Security, and the filter builder were read quickly, without running the app.
