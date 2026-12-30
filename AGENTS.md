# AGENTS.md

Notes for AI agents (and humans) working in this repo. Read [`docs/decisions.md`](docs/decisions.md) first: it lists decisions that are already made; don't relitigate them in code.

## Docs map

- **`README.md`:** the front page. What TruckBed is, the shortest way to a running server, and links.
- **`wiki/`:** for server owners. Installing, configuring and running a server; CI publishes it to the GitHub wiki.
- **`docs/architecture.md`:** how TruckBed is built and why, and the repository layout.
- **`docs/development.md`:** building, testing, CI and releases.
- **`docs/decisions.md`:** decisions already made, and their reasons.
- **`docs/roadmap.md`:** direction, status, what is planned, open questions.
- **`docs/known-issues.md`:** defects, limits and untried paths of what is built.
- **`docs/plugins.md`** and **`plugin-api/README.md`:** the plugin author's reference, and writing a plugin.
- **`DESIGN.md`:** the UI source of truth.
- **`dev/demo/README.md`:** the demo library. **`docs/IDEA.md`:** the original brief, kept as written.
- **Community files:** `CONTRIBUTING.md`, `SUPPORT.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`.

When work changes what a doc says, update the doc in the same commit:

- status and plans in `docs/roadmap.md`, and a fixed defect's line deleted from `docs/known-issues.md`;
- what an owner does or sees in its `wiki/` page;
- UI rules in `DESIGN.md` (bump its version, add a §20 row);
- the README's feature list and screenshots when the user-visible app changes.

## Product principles

TruckBed is for the owner who wants the last word on what their server does ([decision](docs/decisions.md#what-truckbed-is-for)). Every feature is held to these:

- **It works unconfigured.** A feature works on a fresh server with no setting touched, with the default a first-time owner would have picked. Nothing asks to be configured before it does its job.
- **Every choice is the owner's.** A value an owner has reason to change (a limit, a duration, who may do something, a text people read) is a setting or a role's permission, not a constant ([what becomes a setting](docs/decisions.md#a-setting-is-an-owners-choice)).
- **Depth stays out of the way.** A setting few owners need is marked `x-advanced`. It is never left out to keep a page short, and never required.
- **It carries the owner's name.** What a signed-in person sees shows the server's name, logo and theme. "TruckBed" is hardcoded only on the About page, in first-run setup and in license notices.
- **It is a base to build on.** A capability is in the API contract before the UI uses it, so a plugin or a script can do what the app does. The contract, the plugin interface and the shell bridge change by the [compatibility policy](docs/decisions.md#api-and-bridge-compatibility-policy).
- **A gap is written down.** When a change falls short of one of these (a fixed value, a hardcoded name), add its line to `docs/roadmap.md` under "Toward the direction" in the same commit.

## Hard rules

- **Two toolchains.** Day-to-day work uses the host toolchain: rustup (`rust-toolchain.toml`), Node (`.node-version`) and pnpm (`packageManager`). The check, ffmpeg, the real-tool tests, the license notices and the browser tests run only in the dev image (`dev/truckbed <command>`). Don't install system packages or global tools without asking the owner.
- **Separate build folders.** The host builds into `target/`, the dev image into `dev/state/target`. Never point one side at the other's folder: a binary built on one side links that side's libc.
- **Clean room.** Never copy, translate or consult Jellyfin (or Emby/Plex) source code for implementation. TruckBed is a ground-up design. Jellyfin's *published API docs* may be used only for a future, separate compat layer.
- **Generated files are never hand-edited:** `openapi.json`, `settings.schema.json`, `packages/api-client-ts/src/schema.d.ts`. Change the Rust source, run `dev/truckbed codegen`, commit both.
- **`dev/truckbed check` must pass on the final tree of any work that changes code, scripts, tests or build files,** before it is merged into `main`, pushed or handed over. One run on that tree serves all three. A commit that only touches prose docs (`*.md`) doesn't need it.
- **There is one check.** It runs every step once, in the dev image: toolchain pins, spelling, fmt, licenses, clippy, plugins, UI typecheck/lint (with knip)/build, Rust and real-tool tests, codegen drift, license notices, browser tests. CI runs the same steps as two jobs, `dev/truckbed check rest` and `dev/truckbed check browser` ([decision](docs/decisions.md#one-check-in-one-shape)).
- **Several worktrees building at once** each run the tests and browser specs their change touches; the check runs once, on the merged tree.
- **A UI change also runs the specs it touches** before the commit: `dev/truckbed ui-e2e tests/<spec>.ts`.
- **Commits and pushes.** Don't push or open PRs unless asked.

## Conventions

- **Settings:** every setting is a field on a `SettingsSection` (`#[serde(default, deny_unknown_fields)]`, doc comment = help text, `x-restart` if it needs a restart, `x-rescan` if existing titles only pick it up from a metadata refresh), registered in `crates/server/src/config.rs`. No ad-hoc env vars or config files; the env vars that do exist are listed under *Environment variables* below, and a new one gets added there. A technical setting's `x-docs` link names a wiki page and heading (`Hardware-transcoding#graphics-card` is `wiki/Hardware-transcoding.md`); renaming a page or heading breaks that link, and a test says so.
- **Settings startup reads:** a value that could stop the server from starting is checked when it is saved ([decision](docs/decisions.md#a-saved-setting-cant-stop-the-server-from-starting)).
- **API:** routes under `/api/v1`, `camelCase` JSON, errors as `ApiErrorBody { code, message }`. Handlers extract with `crate::extract`, not axum's own types. Every handler carries a `#[utoipa::path]`, so it appears in the contract. A route's request and answer types live beside it (as in `routes/history.rs`): new ones go there, and one in `dto.rs` moves when it is changed.
- **UI:** `DESIGN.md` is the source of truth for all UI work, and a living document: change it when the owner changes the design.
  - **Reading order.** Read `DESIGN.md` §0–3 first and finish with the §19 checklist.
  - **Building blocks.** Build from `@/components` (Radix wrappers), CSS Modules over `src/styles/tokens.css`, Lucide icons and React Router.
  - **Server access.** The TanStack Query hooks in `src/api/` are the only path to the server (through `@truckbed/api-client`).
  - **Player.** The player screen talks to its engine only through `Player` (`src/player/`).
  - **Platform.** Anything device-specific (TV detection, Back keys, full screen, media keys, capabilities) goes through `src/platform/`, which a native shell can override via its versioned bridge. New bridge members are optional and feature-detected.
  - **Strings.** Every string goes in `src/i18n/`: `en.ts`, or for strings only lazy pages use, a module those pages import (`account.ts`, `admin.ts`).
  - **URL-bound text fields** keep a draft with `useDraft` (`src/lib/useDraft.ts`). Bound straight to the URL, a field drops keystrokes on slow devices.
  - **The browser floor** is Vite's default set: use a CSS or JS feature only once every browser in it has it (`DESIGN.md` §18.1). No lint checks that.
  - **End-to-end tests.** `dev/truckbed ui-e2e` runs the Playwright axe/layout sweep.
  - **Long lists** are virtualized.
  - **Size budgets** (`apps/ui/scripts/check-budget.mjs`) are [report-only](docs/decisions.md#size-budgets-are-report-only): read the numbers, but don't trade features or React Compiler memoization for them.
  - **Initial chunk.** `Home`, `ProfileMenu`, `Toaster` and the Radix tooltip implementation are deferred with `deferred()` (`src/components/Boundary.tsx`) + `Suspense`. Don't statically import them from the app entry or shell.
  - **Deferred pieces stay usable.** `Tooltip` and `AccountButton` render their control beside the deferred implementation, so the control stays one element when the code arrives, and the toast store retains early messages.
- **Platforms:** the server targets Linux (x86_64 and aarch64) and its OCI image, nothing else ([decision](docs/decisions.md#linux-and-docker)). No `cfg` split by operating system; `cfg(target_os = "linux")` only where code reads Linux's own interfaces.
- **Media in tests:** synthetic only (`dev/truckbed gen-media`). Never commit real media.
- **Demo library:** fetched by `dev/demo/build-library.sh` from `dev/demo/sources.tsv`. Only that list, the NFO files and the generated `dev/demo/CREDITS.md` are tracked; films and artwork never are. After a change to the list, run the script with `--credits`.

## Environment variables

These are the only env vars TruckBed reads. Anything else is a setting.

- **Bootstrap paths:** `TRUCKBED_{CONFIG,DATA,CACHE}_DIR`.
- **Setting overrides:** `TRUCKBED__<SECTION>__<KEY>` (e.g. `TRUCKBED__SERVER__BIND`), applied by the settings registry on top of `truckbed.toml`.
- **Runtime:** `RUST_LOG` overrides `logging.level` when it is set and not empty.
- **Build time:** `TRUCKBED_TMDB_API_KEY` (`option_env!`) replaces the bundled TMDB key.
- **Dev tooling:**
  - `TRUCKBED_DEV_VAAPI`, `TRUCKBED_DEV_VAAPI_DEVICE` and `TRUCKBED_DEV_HOSTNET` (`dev/truckbed`).
  - `TRUCKBED_DEV_MEDIA_SECONDS` (`gen-media.sh`).
  - `TRUCKBED_API_PROXY` (Vite).
  - `TRUCKBED_ENFORCE_BUDGETS` (`check-budget.mjs`).
- **The demo's update:** `DEMO_PREPARE_CPUS` (`docker/demo/update.sh` and `docker/demo/compose.yaml`; the server doesn't read it).
- **Tests:**
  - `TRUCKBED_SAMPLE_MEDIA`, `TRUCKBED_TEST_PLUGINS`, `TRUCKBED_VAAPI_DEVICE` and `TRUCKBED_NVENC`.
  - The `E2E_*` variables in `dev/scripts/ui-e2e.sh` and `apps/ui/tests`.
  - `dev/truckbed` forwards none of these into the container; set them inside it with `dev/truckbed sh -c '...'`.

## Comments and docs

Comments are documentation, and the repo is public.

- **Describe the code as it is now.** Comments and docs don't cite plan phases or stage codes (Phase 4, D3, C0, 6d), commit hashes, dates or chat options, and don't narrate history ("now", "previously", "changed to"). Name the feature or link the doc section instead.
- **When a decision changes, update every place that states the old behavior.** Don't append a correction elsewhere.
- **Label what isn't built.** Anything not built yet is marked *(planned)*. Never describe it as existing.
- **Fixed means deleted.** A list of open work (known issues, a checklist, a plan's steps, audit findings) only shrinks: delete the entry in the commit that fixes it. Don't mark it fixed, tick it and keep it, or add a list of what was done. Git history is the record.
- **Every path or command a doc names must exist.** When you add a crate, a top-level folder or a doc file, update the layout in `docs/architecture.md`, the README's documentation table and the docs map above in the same commit.
- **Keep personal details out of tracked files.** That covers the maintainer's machines, hostnames, network, hardware and schedule, in docs, comments, fixtures and screenshots alike.
- **Keep bullets short.** One rule or fact per bullet, under about 300 characters. Link to the authoritative section instead of restating it.
- **One home per reader.** What an owner needs to install, configure or run a server is a page in `wiki/`. What a developer needs is in `docs/`. The README is the front page: it links, and doesn't restate what a doc or a wiki page holds.
- **One kind of content per file.** Direction, status and plans go in `docs/roadmap.md`; defects, limits and untried paths in `docs/known-issues.md`; decisions in `docs/decisions.md`; how to build and test in `docs/development.md`. Content of another kind goes to its own file, not to the one that is open.
- **No catch-all sections.** A heading such as "Notes", "Misc", "Other" or "Maintainer tasks" means the content has no home: find it one or leave it out. A to-do only the maintainer can do is an issue, not a doc line.
- **Docs describe the product, not the work.** No account of how work was split or who did it (waves, worktrees, an agent, a review), and no "reported while fixing". How sure a statement is ("read in the code, not run", "unconfirmed") is content and stays.
- **One list, one place.** The repository layout is in `docs/architecture.md` and the commands are in `docs/development.md`; other files link to them. The README's roadmap table follows `docs/roadmap.md` and changes with it.
- **Check a status line when you touch its section.** A *(planned)* mark or a "not yet" beside the lines being edited is held against the code, and corrected if the feature has been built since.
- **Wiki pages** start without an H1 (the file name is the title), link to each other by page name (`[Plugins](Plugins#scripts)`) and into the repository by absolute URL. A heading a help link names keeps its text.

## Code hygiene

- **Reuse before adding.** Search `src/lib`, `src/platform`, existing CSS modules, Rust sibling modules and test helpers before writing a helper, class or harness. If something needs a second copy, turn it into a shared component, token or module.
- **One source of truth.** Use the API types generated in `@truckbed/api-client`; never redeclare them or cast with `as unknown as`/`as never`. If a type is wrong, fix the Rust schema.
- **Derived lists.** Rust lists and names come from their enum or constant, or an exhaustive test ties them to it. Don't document values the code can't produce.
- **Dead code.** When you remove the last user of an export, dependency, CSS class, i18n key or config entry, delete it in the same commit. A crate goes under `[dependencies]` only if non-test code uses it.

## Server correctness

- **Atomic limits.** Enforce limits and invariants in one step: one SQL statement, an `IMMEDIATE` transaction, or a permit taken before the first `.await`. Never count, await, then insert (transcode slots, the last-admin guard, first-run setup).
- **ffmpeg runs.** Every ffmpeg/ffprobe run goes through a shared concurrency limit, and identical runs already in flight are merged. Temp files get unique names, never a fixed `<name>.tmp`.
- **Prepared renditions.** A folder in the store is named by a fingerprint of the rendition's ffmpeg arguments and segment cuts (`crates/transcode/src/prepared.rs`). Whatever changes what a job writes must show in its arguments, or the rendition is never prepared (a text subtitle's file).
- **One plan for a playback.** Whatever feeds the decision or a session's spec is built in `crates/api/src/stream_plan.rs`, which `start_playback` and `truckbed-server prepare` both call. Else a prepared rendition is never found, and nothing fails.
- **The list of request shapes.** What the web player can send is in `crates/server/src/prepare-shapes.json`; `apps/ui/tests/prepare-shapes.spec.ts` holds its qualities, screen heights and field names to the player's. A change to what `detectCapabilities` reports is captured there by hand: nothing fails without it.
- **Blocking I/O.** No `std::fs` or blocking `Path::exists`/`is_dir` calls inside async functions. Use `tokio::fs` or `spawn_blocking`.
- **Secret files.** A file that can hold secrets (`truckbed.toml`, tokens) is written with mode 0600, and a rewrite keeps the existing file's mode.
- **Timeouts.** Every await on something the server doesn't control (a provider, a mail server, a plugin call, a child process) has a wall-clock limit.
- **Addresses in errors.** An HTTP client error loses its URL (`without_url()`) before it is logged or shown: addresses carry keys and tokens.
- **Second routes.** Another way to the same data (an import, a bulk form, a stream) runs the same checks as the first.
- **Changes in more than one step.** A handler is dropped at whichever wait it is at when its client goes away. A change with a step after its first write (an event, a worker told, sessions ended, a file removed) runs in `to_its_end` (`crates/api/src/routes/mod.rs`), after every check that can refuse the request.
- **Video leaves paced.** A response that carries a title's video to a playback goes through `pacing::paced` (`crates/api/src/pacing.rs`), or the total rate for remote streams doesn't hold it.
- **Demo visitors.** A route that changes something is refused for visitors until `crates/api/src/demo.rs` names it, and a read nobody classed fails the contract walk in `crates/api/tests/api/demo.rs`. A read that acts outside the server (a provider call, plugin code, the machine's folders) is hidden from them.
- **Account ids come back.** SQLite gives the highest id out again once its row is gone. Whatever the server keeps by account id in memory (playbacks, stream tokens, live feeds, sign-in steps such as an approved quick-connect code) ends when the account is deleted: `AppState::end_account` is where.

## Tests and CI

- **Fail, don't silently pass.** A test or script that can't do its job fails or shows as skipped; it never returns early as a pass. Gate real-tool tests with `#[ignore = "needs …"]` and run them with `--include-ignored` where the tool exists. Every wait loop ends with an explicit failure.
- **No fixed sleeps.** Wait for something observable (`expect.poll`, `waitForFunction`, a status endpoint). To assert that something did *not* happen, first wait for a later event that does.
- **Status before body.** Check the HTTP status before asserting on body fields, and never turn a failed JSON parse into `Null`.
- **Refusal tests.** A test of a refusal fails when the guard is removed: it aims at something the caller could otherwise reach, with a real object.
- **Limits under load.** Every cap and single-use counter has one test with overlapping requests, as in `crates/api/tests/api/limits.rs`.
- **One API test binary.** The API's integration tests are modules of `crates/api/tests/api/main.rs`: a new file goes in that folder and gets a `mod` line there. A file directly under `tests/` becomes a test binary of its own and links the whole server again.
- **Shared e2e server.** Every spec runs against one server, in parallel, except `*.firstrun.spec.ts`, which get a server of their own that isn't set up. A test that changes what other tests' pages show (a server setting, an installed plugin, a paused worker, a theme offered to everyone) goes in a `*.alone.spec.ts` file and restores the server in a `finally`; otherwise fake the answer with `page.route`.
- **A playback ends with its test.** Specs take `test` from `apps/ui/tests/test.ts` (the lint refuses Playwright's own), which ends what the test's pages played; a context a test makes itself and plays in goes through `playbacks.watch(...)`. The run ends a playback left on the shared server and lists it by name, with the tests that needed a second try.
- **A second try, and its list.** A full run tries a failed browser test once more; one that then passes is listed at the end of the check and in `dev/state/e2e-flaky.log`, and doesn't fail it. A test on that list twice is fixed or deleted. No spec sets retries of its own.
- **A second try must be able to pass.** A test names its accounts and what it creates with `unique(info, …)` (`apps/ui/tests/unique.ts`), so a try doesn't meet what the one before left.
- **A test at the lowest level that shows it.** What the server refuses or stores is a Rust API test; logic with no page is a `LOGIC` spec; a browser test is for what needs a browser (layout, focus, input, real media). A fix gets its test at the lowest of these that reproduces the bug.
- **The browser suite has a ceiling.** A full run fails above `CEILING` test runs (`dev/scripts/ui-e2e.sh`): every run is paid for in every check. Before adding a browser test, look for one that already opens the page and can assert it. Raising the number is the owner's call.
- **Waits come from the shared helpers:** `settled`, `idle` and `opened` (`apps/ui/tests/wait.ts`), `showControls` for the player. A test doesn't press outside or send a key to an overlay on a wait of its own.
- **Spec routing.** A spec runs at the desktop tier (`lg`) alone. It runs at another only when what it drives or asserts differs there: one `ROUTED` entry in `apps/ui/playwright.config.ts`, with its tiers and why. Pure logic with no page goes in `LOGIC`. `tests/routing.spec.ts` checks both.
- **A test that needs fewer tiers than its spec** skips the others in its first line, with the reason. A whole spec is never skipped at runtime.
- **Iterate narrow, finish wide.** While fixing a failing spec, rerun that spec (`dev/truckbed ui-e2e tests/<spec>.ts`), not the whole check. Run the check once, on the final tree.
- **Pixel baselines** are updated with a narrowed run (`dev/truckbed ui-e2e tests/pixels.spec.ts --update-snapshots`), for every tier, and the PNGs are looked at before they are committed.
- **Pin build inputs.** Actions are pinned by commit SHA and base images by version or digest. Dependabot (`.github/dependabot.yml`) updates them.
- **Toolchain pins move together.** The Rust version in `rust-toolchain.toml` and the Node major in `.node-version` match the `FROM` lines of `dev/Dockerfile` and `docker/Dockerfile`; the check fails when they differ.
- **A check step names its half.** A new step is a line of `STEPS` in `dev/scripts/check.sh`: `rest`, `browser` or `both`. CI runs each half on a machine of its own, so a half builds what it uses from the tree: a restored build folder never stands in for a step.

## UI rules

These add to the **UI** convention above.

- **Focus.** Never set `outline: none` without a replacement at least as visible as the 2px focus ring (DESIGN.md §12.3). That includes invalid, selected and highlighted states.
- **Screen edges.** Anything sticky or fixed to a screen edge adds the safe-area and overscan insets, not just `--topbar-h`/`--tabbar-h`. The sidebar is the exception: it takes the overscan margin's place on its side (DESIGN.md §5.1).
- **i18n strings.** Every value is a complete phrase translators can reorder: no fragments glued together in JSX, no leading spaces or colons. A key from a lazy bundle (`admin.ts`, `account.ts`) is used only in a module that imports that bundle.
- **Lazy bundle check.** The UI lint runs `apps/ui/scripts/check-i18n-bundles.mjs`: a module naming a lazy-only key must import the bundle itself. A bundle reached through another module's imports doesn't count.
- **Live regions.** A live region stays mounted (only its text changes), and never sits on a value that changes more than about once a second.
- **Mutations.** Toasts, Undo and cache writes go in `useMutation`'s own callbacks (or after `mutateAsync`), not per-call `mutate` callbacks that die on unmount. Mutations that write the same resource share a `scope`, so they run in order.
- **Changes across a sign-in.** A change the server refuses because the session ended is kept, and made once its account signs in again (`src/api/client.ts`). A request that is wrong or of no use minutes later takes `middleware: [neverHeld]`.
- **Offline state.** Only a real network failure marks the server unreachable. A proxy's 502/503/504 is an HTTP error, not "offline".
- **Code that loads later.** Every deferred component and dynamic `import()` has a failure path the viewer can recover from: a boundary for a component (DESIGN.md §9, page stopped), a handled rejection for anything else. A component is deferred with `deferred()` (`src/components/Boundary.tsx`), not React's `lazy()`, which keeps a failed import for as long as the page is open; the lint refuses `lazy` anywhere else.
- **Writes from queries.** Data that decides a write (a resume position, a chosen folder) never comes from a stale or placeholder query: wait for the fresh answer (`isPlaceholderData`).
- **Form dialogs** are mounted only while open (`{editing && <RoleDialog … />}`), so a reopened one starts clean.
- **Demo visitors.** What a visitor is shown is decided by `shows()` in `src/lib/session.ts` alone. A control whose first step is a read the server hides from visitors asks for a need of its own there; one whose change is refused stays, and the API client's one toast says so (DESIGN.md §2.4, §6.8).

## Maintainer only

These apply only in the maintainer's own environment.

- **Dev server for owner checks:** when asked to leave it running, use `TRUCKBED_DEV_VAAPI=1 dev/truckbed server` as a persistent background process and verify `http://127.0.0.1:8420/health`. `dev/truckbed check` can stop the container, so re-check health afterward and restart it if needed (unless the owner asks for it to stay down).
