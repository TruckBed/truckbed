#!/usr/bin/env bash
# The project's check, in one place, so `dev/truckbed check` locally is what CI runs on Linux x86_64.
#   check.sh          every step once, the quick ones first and the browser tests last. Runs only in
#                     the dev container (dev/truckbed check), which has every tool it needs.
#   check.sh rest     one half of it: every step but the browser tests.
#   check.sh browser  the other half: the browser tests, and what they need from this tree. CI runs
#                     the halves as two jobs, side by side. Both run in the dev container.
#   check.sh steps [rest|browser]
#                     prints the names of the steps that the check or a half runs, one per line, and
#                     runs none of them. Works on the host too.
#   check.sh docs     only the two checks that read the docs: the spelling, and the settings' help
#                     links naming wiki pages and headings that exist. Runs on the host, without
#                     the dev image
#                     (dev/truckbed check docs): CI runs it for a change that touches only docs.
# `dev/truckbed check`, whole, must pass before work is merged or pushed.
# A check that passes, or a half, ends by deleting build output no build has used for a week
# (dev/scripts/prune-target.sh), so the build folder doesn't keep every old version of every crate.
# One that ran the browser tests then lists those that needed a second try (dev/scripts/ui-e2e.sh).
set -euo pipefail
cd "$(dirname "$0")/../.."

SPELLING="spelling (US English in docs, comments and copy)"

# Every step of the check, in the order they run. Each line is the step's half, its function and its
# name. The half says which of CI's two jobs runs it:
#   rest      the one that runs every step but the browser tests
#   browser   the one that runs the browser tests, with what only they need
#   both      each of them: what both halves need
# The jobs run on two machines, so a half has to pass on a fresh checkout, without the other. What a
# restored build folder holds may come from another commit, and never stands in for what a step
# makes: ui-e2e.sh builds the test plugin and writes the license notices only when they are missing,
# so the browser half has a step for each. In the whole check the test plugin's step finds the
# build of the plugins step up to date.
STEPS=(
    "rest     toolchain_pins       toolchain versions (rust-toolchain.toml and .node-version against the Dockerfiles)"
    "rest     version_tag          a version tag is held to the workspace's version (dev/scripts/ci-tag-version.sh)"
    "rest     spelling             $SPELLING"
    "rest     rust_format          rustfmt"
    "rest     dependency_licenses  dependency licenses and sources (deny.toml)"
    "rest     clippy_workspace     clippy"
    "rest     plugins              plugins (SDK, examples, test plugin for wasm32-wasip2)"
    "both     npm_packages         npm packages"
    "rest     ui_lint              UI typecheck + lint"
    "both     ui_build             UI build"
    "rest     ui_size              UI size report (budgets report-only)"
    "rest     clippy_embed_ui      clippy (embed-ui, needs the UI build)"
    "rest     sample_media         sample media (synthetic, for the tests that run the real ffmpeg and ffprobe)"
    "rest     rust_tests           tests (with those that need ffmpeg, ffprobe and the built plugins)"
    "rest     codegen_drift        codegen drift"
    "browser  test_plugin          test plugin (for the browser tests)"
    "browser  server_notices       third-party license notices (the server's crates)"
    "browser  browser_tests        UI end-to-end (Playwright: axe + layout at xs/md/lg/TV)"
)

# Prints a step's name, and first how long the step before it took.
step_started=
step() {
    [ -z "$step_started" ] || printf '\n    took %d s\n' "$((SECONDS - step_started))"
    step_started=$SECONDS
    printf '\n\033[1;35m==> %s\033[0m\n' "$*"
}

# Fills `chosen` with the lines of STEPS that a half runs, or with all of them when none is given.
choose() {
    local wanted="${1:-}" line half run name
    chosen=()
    for line in "${STEPS[@]}"; do
        read -r half run name <<<"$line"
        case "$half" in
            rest | browser | both) ;;
            *) echo "check.sh: a step's half is rest, browser or both, and this one's is \"$half\": $line" >&2; exit 1 ;;
        esac
        if [ -z "$name" ] || ! declare -F "$run" >/dev/null; then
            echo "check.sh: a step is a half, a function of this script and a name, and this one isn't: $line" >&2
            exit 1
        fi
        if [ -z "$wanted" ] || [ "$half" = both ] || [ "$half" = "$wanted" ]; then chosen+=("$line"); fi
    done
}

print_steps() {
    local line name
    choose "$@"
    for line in "${chosen[@]}"; do
        read -r _ _ name <<<"$line"
        echo "$name"
    done
}

run_steps() {
    local line run name
    choose "$@"
    # The sample media and the browser tests' output live in the container's /state (dev/state).
    if [ ! -d /state ]; then
        echo "check.sh runs in the dev container: dev/truckbed check" >&2
        exit 2
    fi
    for line in "${chosen[@]}"; do
        read -r _ run name <<<"$line"
        step "$name"
        "$run"
    done
}

docs_check() {
    step "$SPELLING"
    spelling

    step "the settings' help links name wiki pages and headings that exist"
    local out test=config::tests::docs_links_name_existing_headings
    out="$(cargo test -p truckbed-server --locked --lib -- --exact "$test")" || { echo "$out"; exit 1; }
    echo "$out"
    # A renamed test would match nothing, and cargo calls that a pass.
    grep -q '^test result: ok\. 1 passed' <<<"$out" || { echo "the test $test didn't run" >&2; exit 1; }
}

toolchain_pins() {
    local rust node file found v mismatch=0
    rust="$(sed -n 's/^channel *= *"\([^"]*\)".*/\1/p' rust-toolchain.toml)"
    node="$(tr -d '[:space:]' <.node-version)"
    node="${node#v}"
    node="${node%%.*}"
    [ -n "$rust" ] || { echo "rust-toolchain.toml names no channel" >&2; exit 1; }
    [ -n "$node" ] || { echo ".node-version is empty" >&2; exit 1; }
    for file in dev/Dockerfile docker/Dockerfile; do
        found=
        while read -r v; do
            found=1
            if [ "$v" != "$rust" ]; then
                echo "$file builds from rust:$v-..., but rust-toolchain.toml pins Rust $rust." >&2
                mismatch=1
            fi
        done < <(sed -n 's/^FROM rust:\([^-[:space:]]*\)-.*/\1/p' "$file")
        [ -n "$found" ] || { echo "$file has no FROM rust:<version>-... line to compare" >&2; exit 1; }
        found=
        while read -r v; do
            found=1
            if [ "$v" != "$node" ]; then
                echo "$file builds from node:$v-..., but .node-version pins Node $node." >&2
                mismatch=1
            fi
        done < <(sed -n 's/^FROM node:\([^-[:space:]]*\)-.*/\1/p' "$file")
        [ -n "$found" ] || { echo "$file has no FROM node:<major>-... line to compare" >&2; exit 1; }
    done
    if [ "$mismatch" -ne 0 ]; then
        echo "Change the pin and the Dockerfiles' FROM lines together." >&2
        exit 1
    fi
    echo "Rust $rust, Node $node"
}

version_tag() {
    # CI runs the script only for a version tag, so here it is held to the version cargo gives the
    # server: that version's tag passes, and a tag one step off doesn't.
    local version
    version="$(cargo metadata --no-deps --locked --format-version 1 \
        | jq -r '.packages[] | select(.name == "truckbed-server") | .version')"
    [ -n "$version" ] || { echo "cargo metadata names no version for truckbed-server" >&2; exit 1; }
    dev/scripts/ci-tag-version.sh "v$version"
    if dev/scripts/ci-tag-version.sh "v$version.1" 2>/dev/null; then
        echo "ci-tag-version.sh took v$version.1 for the tag of version $version" >&2
        exit 1
    fi
}

spelling() {
    dev/scripts/check-spelling.sh
}

rust_format() {
    cargo fmt --all --check
}

dependency_licenses() {
    cargo deny check licenses bans sources
    cargo deny --manifest-path plugin-api/Cargo.toml check licenses bans sources
    # about.toml (the license notices) lists the same licenses as deny.toml.
    licenses() { sed -n "/^$2 = \\[/,/^\\]/p" "$1" | grep -o '"[^"]*"' | sort; }
    if ! diff <(licenses deny.toml allow) <(licenses about.toml accepted); then
        echo "about.toml's accepted list differs from deny.toml's allow list." >&2
        exit 1
    fi
}

clippy_workspace() {
    cargo clippy --workspace --all-targets --locked -- -D warnings
}

plugins() {
    dev/scripts/plugins.sh check
}

npm_packages() {
    pnpm install --frozen-lockfile
}

ui_lint() {
    pnpm -r typecheck
    pnpm --filter @truckbed/ui lint
}

ui_build() {
    pnpm --filter @truckbed/ui build
}

ui_size() {
    pnpm --filter @truckbed/ui budget
}

clippy_embed_ui() {
    cargo clippy -p truckbed-server --features embed-ui --locked -- -D warnings
}

sample_media() {
    # Regenerated when its version stamp is missing or differs from gen-media.sh's.
    dev/scripts/gen-media.sh --ensure /state/media
}

rust_tests() {
    # The tests that need those are #[ignore]d, so a plain `cargo test` shows them as ignored
    # instead of passed. Three stay out, by name: two need a GPU (dev/hwtest runs them), one needs
    # the network.
    TRUCKBED_SAMPLE_MEDIA=/state/media TRUCKBED_TEST_PLUGINS="${CARGO_TARGET_DIR:-target}/plugins/wasm32-wasip2/release" \
        cargo test --workspace --locked --tests -- --include-ignored \
        --skip vaapi_transcodes_on_the_gpu --skip nvenc_transcodes_on_the_gpu --skip wikidata_live
    # On their own: an example marked `ignore` isn't meant to compile, and --include-ignored would try.
    cargo test --workspace --locked --doc
}

codegen_drift() {
    dev/scripts/codegen.sh --no-install
    if ! git diff --exit-code -- openapi.json settings.schema.json packages/api-client-ts/src/schema.d.ts; then
        echo "Generated files are stale. Run dev/truckbed codegen and commit the result." >&2
        exit 1
    fi
    # The demo library's credits are made from its list.
    dev/demo/build-library.sh --credits --check
    docker/demo/test-update.sh
    dev/demo/test-build-library.sh
}

test_plugin() {
    dev/scripts/plugins.sh
}

# After the UI build, which empties the folder they go in.
server_notices() {
    dev/scripts/notices.sh
}

browser_tests() {
    dev/scripts/ui-e2e.sh
}

prune() {
    step "build output no build has used for a week"
    dev/scripts/prune-target.sh
}

case "$#:$*" in
    0: | 1:rest | 1:browser)
        run_steps "$@"
        prune
        case "${1:-}" in
            rest) step "one half of the check passed: every step but the browser tests" ;;
            browser) step "one half of the check passed: the browser tests" ;;
            *) step "all checks passed" ;;
        esac
        # Said by the browser tests already, and again as the last thing on the screen: it fails nothing.
        [ "${1:-}" = rest ] || cat /state/e2e-flaky-last-run.txt
        ;;
    1:steps | "2:steps rest" | "2:steps browser")
        print_steps "${@:2}"
        ;;
    1:docs)
        docs_check
        prune
        step "docs checks passed"
        ;;
    *) echo "usage: check.sh [rest|browser|steps [rest|browser]|docs]" >&2; exit 2 ;;
esac
