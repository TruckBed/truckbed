# Development

How to build, run, test and ship TruckBed, for contributors. [`AGENTS.md`](../AGENTS.md) holds the working rules, [`architecture.md`](architecture.md) how the pieces fit, [`CONTRIBUTING.md`](../CONTRIBUTING.md) how to send a change.

## What you need

A Linux machine with git, bash and:

- **rustup.** On first use it installs the Rust version, components and targets that [`rust-toolchain.toml`](../rust-toolchain.toml) names.
- **Node**, the version in [`.node-version`](../.node-version).
- **pnpm through corepack** (`corepack enable`). Its version is `packageManager` in [`package.json`](../package.json).
- **Docker**, for the dev image ([`dev/Dockerfile`](../dev/Dockerfile)).

There are two toolchains ([decision](decisions.md#host-toolchain)):

- **The host's** is for day-to-day work: `cargo`, `pnpm` and the editor work without a container.
- **The dev image's** has the same pinned Rust and Node, plus ffmpeg, headless Chromium and the license tools. The check, the real-tool tests and the browser tests run there, so their results don't depend on your machine's ffmpeg or fonts.

## First build and run

1. `git clone https://github.com/TruckBed/truckbed.git && cd truckbed`
2. `dev/truckbed image` builds the dev image.
3. `dev/truckbed gen-media` makes synthetic sample media in `dev/state/media`.
4. `dev/truckbed ui` builds the web UI, which the server serves.
5. `dev/truckbed server` builds and runs the server on `http://127.0.0.1:8420`.

Open that address and enter the setup token from the server's log or `dev/state/config/setup-token`. Create the admin, then add libraries by their paths in the container: `/state/media/movies` (Movies) and `/state/media/tv` (Shows).

## Commands

`dev/truckbed` is the entry point to the dev image. Everything it runs is in the container, except `image`, `check steps` and `check docs`.

| Command | What it does |
|---|---|
| `dev/truckbed image` | Builds the dev image: once, and when `dev/Dockerfile` changes |
| `dev/truckbed check` | [The check](#the-check) |
| `dev/truckbed check rest`, `dev/truckbed check browser` | One half of the check each, for CI's two jobs |
| `dev/truckbed check steps` | On the host: the names of the check's steps, or a half's with `rest` or `browser` |
| `dev/truckbed check docs` | On the host: the two checks that read the docs |
| `dev/truckbed ui` | Builds the web UI into `apps/ui/dist`, with the third-party license notices |
| `dev/truckbed server [args]` | Runs the server on `http://127.0.0.1:8420`, serving `apps/ui/dist` |
| `dev/truckbed ui-dev` | Vite dev server on `http://127.0.0.1:5173`, with `dev/truckbed server` running |
| `dev/truckbed ui-e2e [args]` | The [browser tests](#browser-tests); needs the UI built |
| `dev/truckbed codegen` | Regenerates the [generated files](#generated-files) |
| `dev/truckbed gen-media` | Synthetic sample media in `dev/state/media` |
| `dev/truckbed <command>` | Any command in the container, e.g. `dev/truckbed cargo test -p truckbed-transcode` |

On the host, plain `cargo ...` and `pnpm ...` work, as do `dev/scripts/codegen.sh`, `dev/scripts/plugins.sh` (builds the plugins), `dev/scripts/check-spelling.sh` and `dev/scripts/prune-target.sh`.

- `TRUCKBED_DEV_VAAPI=1` passes a GPU render node into the container, e.g. for `dev/truckbed server`. `TRUCKBED_DEV_VAAPI_DEVICE` picks the node.
- `TRUCKBED_DEV_HOSTNET=1` uses the host's network, only for when Docker's bridge is broken.
- `dev/truckbed server` and `dev/truckbed ui-dev` share a Docker network, `truckbed-dev`, made on first use: the UI's dev server reaches the API by the server container's name.
- [`AGENTS.md`](../AGENTS.md#environment-variables) lists every environment variable.
- [`dev/demo/README.md`](../dev/demo/README.md) covers the demo library.

## The check

There is one check, [`dev/scripts/check.sh`](../dev/scripts/check.sh) ([decision](decisions.md#one-check-in-one-shape)):

| Command | What runs | When it must pass |
|---|---|---|
| `dev/truckbed check` | Every step once | On the final tree of work that changes code, scripts, tests or build files, before it is merged, pushed or handed over |
| `dev/truckbed check rest`, `dev/truckbed check browser` | Every step but the browser tests; the browser tests and what they need | CI runs them as two jobs, side by side |
| `dev/truckbed check docs` | On the host: spelling, and that the settings' help links name wiki pages and headings that exist | CI runs it for a docs-only change |

A commit that only touches prose (`*.md`) doesn't need the full check. The full check's steps, in order:

1. The Rust and Node pins match the `FROM` lines of `dev/Dockerfile` and `docker/Dockerfile`.
2. The version tag script accepts the workspace's version and refuses another.
3. Spelling (US English).
4. rustfmt.
5. Dependency licenses and sources (`deny.toml`), and `about.toml`'s list matching it.
6. clippy, with warnings as errors.
7. Plugins (SDK, examples, test plugin): rustfmt, clippy and build for `wasm32-wasip2`.
8. The npm packages.
9. UI typecheck and lint (with knip).
10. UI build.
11. UI size report ([report-only](decisions.md#size-budgets-are-report-only)).
12. clippy for the server with the UI embedded (`embed-ui`).
13. Synthetic sample media.
14. Rust tests, with those that need ffmpeg, ffprobe and the built plugins; then the doc tests.
15. Codegen drift, the demo library's credits, and the tests of the demo's update and library scripts.
16. The test plugin the browser tests install (built in step 7 already, when the whole check runs).
17. Third-party license notices for the server's crates.
18. Browser tests.

Steps 16 to 18 are the `browser` half and steps 8 and 10 are in both; the others are the `rest` half. The list is `STEPS` in the script.

A check that passes, a half or `check docs` included, ends by [pruning](#build-folders) its build folder.

**Room and time,** roughly, on Linux x86_64: the dev image takes 4 GB, and a check fills 13 GB in `dev/state/target`, 2.2 GB of crates and test browsers and 0.4 GB of `node_modules`. It takes 10 to 12 minutes with earlier build output and `CARGO_BUILD_JOBS=4`; the first one takes longer. `dev/truckbed` passes that variable into the container.

## Tests

While working, run the tests and specs your change touches. The rules for writing them are in [`AGENTS.md`](../AGENTS.md#tests-and-ci).

### Rust

- **Unit tests** sit in the crates, beside the code: `cargo test -p truckbed-db`.
- **API tests** are one test binary, the modules of `crates/api/tests/api/main.rs`.
- **Real-tool tests** are marked `#[ignore]`, so a plain `cargo test` shows them as ignored. The check runs them with `--include-ignored`, the sample media and the built plugins.
- The check leaves out three by name: two need a GPU ([hardware tests](#hardware-tests)) and one needs the network.

### Browser tests

`dev/truckbed ui-e2e` ([`dev/scripts/ui-e2e.sh`](../dev/scripts/ui-e2e.sh)) builds the server, fills a throwaway one with the sample media and runs:

- **Playwright at four screen sizes:** `xs` (phone, 390×844), `md` (tablet, 1024×768), `lg` (desktop, 1440×900) and `tv` (1920×1080, with a TV's user agent). Pure logic specs run once, as `logic`.
- **Routing:** a spec runs at `lg` alone unless `ROUTED` in `apps/ui/playwright.config.ts` names its tiers, with the reason. `LOGIC` names the pure logic specs.
- **`*.alone.spec.ts`** change the server for everyone, so they run afterwards, one at a time.
- **`*.firstrun.spec.ts`** set up a new server, at `lg` and `xs`, each on a server of its own.
- **Pixel baselines** (`apps/ui/tests/pixels.spec.ts`) are committed in `apps/ui/tests/__screenshots__/`. To change them on purpose, run `dev/truckbed ui-e2e tests/pixels.spec.ts --update-snapshots` and look at the PNGs before committing.

Arguments go to Playwright and narrow the run, e.g. `dev/truckbed ui-e2e tests/player.spec.ts`. A narrowed run waits 5 s for an expectation instead of 15 s and doesn't try a failed test again; one that matches no test fails.

A full run takes eight workers, or one per CPU on a machine with fewer, in CI too. It tries a failed test once more, lists at its end what passed only then, and fails above `CEILING` test runs (`dev/scripts/ui-e2e.sh`). For one spec by those rules: `dev/truckbed sh -c 'E2E_FULL_RUN=1 dev/scripts/ui-e2e.sh tests/<spec>.ts'`.


A failed run leaves traces in `dev/state/playwright-results*` and the server's log in `dev/state/e2e-server-failed.log`. The failed tries of tests that then passed are kept in `dev/state/playwright-flaky/` for 14 days and listed in `dev/state/e2e-flaky.log`.

## Generated files

Never edit these by hand. Change the source, run `dev/truckbed codegen` and commit the result with it.

| File | Made from |
|---|---|
| `openapi.json` | The API's routes (`crates/api`) |
| `settings.schema.json` | The settings registry |
| `packages/api-client-ts/src/schema.d.ts` | `openapi.json` |

The check regenerates them and fails when that changes a committed file. `dev/demo/CREDITS.md` is generated too, from the demo library's list ([how](../dev/demo/README.md)).

## Build folders

- The host builds into `target/`, the dev image into `dev/state/target`. Never point one at the other's folder: a binary links the libc of the side that built it.
- `dev/state/` also holds the dev server's config, data and cache, the container's cargo cache, the sample media and test results. Git ignores it.
- `node_modules` is shared by both sides, so the container mounts the host's pnpm store.
- `dev/scripts/prune-target.sh` deletes build output no build has used for a week, from the folder of the side it runs on. `--dry-run` lists it first.

## Hardware tests

CI encodes in software only, so GPU backends are tested by hand with [`dev/hwtest`](../dev/hwtest):

| Command | Where the tests run |
|---|---|
| `dev/hwtest vaapi [render node]` | AMD or Intel, in the dev container on this machine |
| `dev/hwtest vaapi <ssh host> [render node]` | The same, on another machine |
| `dev/hwtest nvenc [ssh host]` | NVIDIA, on this machine or another |

The render node defaults to `/dev/dri/renderD128`. `nvenc` and remote runs build the tests in the dev container and run them in a small container with the release image's ffmpeg and drivers. They need rsync here, and Docker (with the NVIDIA Container Toolkit for `nvenc`) on the card's machine.

## CI

[`.github/workflows/ci.yml`](../.github/workflows/ci.yml) ([decision](decisions.md#ci-scope)). "Full runs" are pushes to `main` and pull requests that touch more than docs, `v*` tags and runs on demand.

| Job | When | What it does |
|---|---|---|
| check, all but the browser tests (Linux x86_64) | Full runs | `dev/truckbed check rest` in the dev image |
| check, the browser tests (Linux x86_64) | Full runs | `dev/truckbed check browser` in the dev image |
| Linux aarch64 | Full runs | clippy and the Rust tests with the pinned toolchain; real-tool tests stay ignored |
| image-build | Full runs | Builds the release image for amd64, starts it and waits for healthy |
| docs | Pushes to `main` and pull requests that only touch docs | `dev/truckbed check docs` |
| version | `v*` tags, on demand | Holds a version tag to the code's version |
| advisories | Weekly, `v*` tags, on demand | Looks up known vulnerabilities in the locked crates (`cargo deny check advisories`) |

- **Docs-only** means every changed file is a `*.md`, under `docs/`, `LICENSE` or an issue form (`dev/scripts/ci-docs-only.sh`).
- A newer push to a pull request cancels its run; pushes to `main` wait their turn.
- **The wiki** has a workflow of its own, [`.github/workflows/wiki.yml`](../.github/workflows/wiki.yml): a push to `main` that changes `wiki/` publishes the folder to the GitHub wiki.
- Actions are pinned by commit, base images by version. Dependabot (`.github/dependabot.yml`) opens weekly pull requests for crates, npm packages, actions and images.

## Images and releases

There are no releases yet.

The release image is [`docker/Dockerfile`](../docker/Dockerfile). To build it: `docker build -f docker/Dockerfile -t ghcr.io/truckbed/truckbed:dev .` (add `--network host` if downloads stall). Dependencies compile as a layer of their own, so a rebuild after a code change compiles only the workspace's crates.

| Trigger | What CI publishes | Needs to pass first |
|---|---|---|
| Push to `main`, not docs-only | `ghcr.io/truckbed/truckbed:edge`, amd64, labeled with its commit | Both check jobs, aarch64, image-build |
| `v*` tag | The tag and `:latest`, amd64 and arm64 | The same, advisories and the version job |
| Run on demand with `image` ticked | The branch's name, amd64 and arm64 | The same as a tag |

- A version tag is `v` plus the workspace's version in `Cargo.toml` (`v0.1.0` for `0.1.0`). Any other tag fails and publishes nothing (`dev/scripts/ci-tag-version.sh`).
- The public demo follows `:edge` ([decision](decisions.md#the-demo-follows-main), `docker/demo/`).
- A changelog, SBOM, provenance, signing and GitHub releases *(planned)*: see DOC-004 and TB-036 in [`known-issues.md`](known-issues.md).

## Repository settings

What the workflows and the docs rely on in the repository's settings on GitHub. A new repository starts without them:

- **Wikis** switched on, and the wiki's first page made once on the website. The wiki's git repository doesn't exist before that, and `wiki.yml` fails.
- **Discussions** switched on: `SUPPORT.md`, `CONTRIBUTING.md` and the issue forms send questions there.
- **Private vulnerability reporting** switched on: `SECURITY.md` and `CODE_OF_CONDUCT.md` link to its form.
- **The `truckbed` package public,** once CI has published it: a demo pulls `:edge` without signing in.
- **Workflow permissions** can stay read-only by default: each workflow asks for what it needs (`packages: write` to publish an image, `contents: write` to publish the wiki).

## Docs

A change to what a doc says updates the doc in the same commit. Docs are US English.

| Where | What it holds |
|---|---|
| [`README.md`](../README.md) | The front page |
| `docs/` | Technical documentation for people who develop TruckBed |
| `wiki/` | How-to for server owners. `.github/workflows/wiki.yml` publishes it to the GitHub wiki, overwriting edits made on the web |
| [`DESIGN.md`](../DESIGN.md) | The UI's rules |
| [`AGENTS.md`](../AGENTS.md) | The working rules, for people and AI agents |
| [`plugin-api/README.md`](../plugin-api/README.md) | Writing a plugin |
