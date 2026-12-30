#!/usr/bin/env bash
# End-to-end UI checks against a real, throwaway server :
#   1. builds and starts truckbed-server on a temp config/data/cache, serving apps/ui/dist;
#   2. creates the admin through the first-run setup API and adds the synthetic sample
#      libraries (dev/scripts/gen-media.sh), then waits for the scan;
#   3. runs the Playwright suite (axe + screenshots at xs/md/lg/TV) in three phases. Two use that
#      server: the tier projects (and `logic`, the pure-logic specs) in parallel, then the
#      `alone` project (`*.alone.spec.ts`: tests that change the server for everyone) one test
#      at a time. The third, `firstrun` (`*.firstrun.spec.ts`), sets a server up through the UI:
#      each of its projects gets a throwaway server of its own that nobody has set up, on the
#      ports after the first server's. Every phase always runs; the script fails if one did, and
#      says which. A playback left on the shared server after a phase is ended and listed.
# Runs inside the dev container (dev/truckbed ui-e2e, and from dev/scripts/check.sh). Needs the UI
# built first; the server's license notices (dev/scripts/notices.sh) are added when missing.
# Screenshots land in /state/screens/e2e; each phase's failures (traces, error
# context) in /state/playwright-results, /state/playwright-results-alone and
# /state/playwright-results-firstrun, and its JSON report in /state/playwright-report-<phase>.json.
# After a failure the servers' logs are in /state/e2e-server-failed.log and
# /state/e2e-server-<firstrun project>-failed.log.
#
# With no arguments this is a full run (E2E_FULL_RUN=1, read by apps/ui/playwright.config.ts):
# every test, with a 15 s expect timeout. It runs the same everywhere, in CI too: eight Playwright
# workers, or one per CPU on a machine with fewer. A test that fails is tried once more (a
# first-run test isn't: its server is set up once).
#
# What went wrong without failing the run is listed at its end: a test that passed only on its second
# try, and a playback left on the shared server (its user, title and how it plays). What is kept:
#   /state/e2e-flaky.log                 one line per listing, of every run; never emptied here. A
#                                        test that is on it twice is fixed or deleted
#   /state/e2e-flaky-last-run.txt        this run's list, which dev/scripts/check.sh shows again
#   /state/playwright-flaky/<run>/       the failed tries' results, with their traces, for 14 days
# With CI set, each is a warning on the workflow run's page too.
#
# A full run also fails when it held more test runs than CEILING, below.
#
# Arguments go to Playwright and narrow the run to what a change touches:
#   dev/truckbed ui-e2e tests/player.spec.ts
#   dev/truckbed ui-e2e tests/pixels.spec.ts --update-snapshots    (then review the PNGs)
# E2E_PW_ARGS does the same, for callers inside the container. A narrowed run has a 5 s expect
# timeout and no second try. To see one spec by a full run's rules:
#   dev/truckbed sh -c 'E2E_FULL_RUN=1 dev/scripts/ui-e2e.sh tests/<spec>.ts'
# The arguments narrow every phase; a phase may match nothing, but a run that matches no test at all
# fails (a mistyped path doesn't pass). With --project, the run is one Playwright invocation with
# the projects given.
set -euo pipefail
cd "$(dirname "$0")/../.."

# The most test runs a full run may hold: one test at one tier is one. Every check pays for each of
# them. Raising the number is the owner's call, in the commit that needs it (docs/decisions.md,
# "A ceiling on the browser suite").
CEILING=1560

PORT="${E2E_PORT:-8431}"
BASE="http://127.0.0.1:$PORT"
MEDIA="${TRUCKBED_SAMPLE_MEDIA:-/state/media}"
TMP="$(mktemp -d /state/e2e.XXXXXX)"
export E2E_BASE="$BASE" E2E_USER=admin E2E_PASSWORD="e2e-$(head -c 12 /dev/urandom | od -An -tx1 | tr -d ' \n')"

# shellcheck disable=SC2206
ARGS=(${E2E_PW_ARGS:-} "$@")
[ "${#ARGS[@]}" -gt 0 ] || E2E_FULL_RUN=1
export E2E_FULL_RUN="${E2E_FULL_RUN:-0}"

[ -f apps/ui/dist/index.html ] || { echo "build the UI first (pnpm --filter @truckbed/ui build)" >&2; exit 1; }
# The UI build empties dist and writes only the npm packages' license notices; About links to the
# server's too, so they are written here when missing (after a UI build alone, say).
[ -f apps/ui/dist/licenses/third-party-server.html ] || dev/scripts/notices.sh
dev/scripts/gen-media.sh --ensure "$MEDIA"
# The test plugin the plugins pages install (tests/plugins.alone.spec.ts), built by dev/scripts/plugins.sh.
export E2E_PROBE_PLUGIN="${E2E_PROBE_PLUGIN:-${CARGO_TARGET_DIR:-target}/plugins/wasm32-wasip2/release/truckbed_plugin_probe.wasm}"
[ -f "$E2E_PROBE_PLUGIN" ] || dev/scripts/plugins.sh >/dev/null

cargo build -q -p truckbed-server --locked
SERVERS=()
# Starts a throwaway server that isn't set up yet, on a config, data and cache folder of its own
# under $TMP/<name>, and waits until it answers.
#   start_server <name> <port>
# TMDB off: the built-in project key would otherwise look up every synthetic title online,
# making the run slow, rate-limited and the pixel baselines dependent on TMDB's data.
# Every playback goes into the watch history, however short: the samples last 20 s, under the
# default minute (tests/history.spec.ts). Nothing else reads the history.
start_server() {
    local dir="$TMP/$1" port="$2" pid
    mkdir -p "$dir"
    # With host networking (dev/truckbed) the ports are the host's: another program that has this one
    # would answer the wait below in the server's place.
    if curl -s -o /dev/null --max-time 5 "http://127.0.0.1:$port/"; then
        echo "port $port, for the $1 server, is taken: another program answers on it (set E2E_PORT)" >&2
        return 1
    fi
    TRUCKBED__SERVER__BIND="127.0.0.1:$port" TRUCKBED__SERVER__WEB_DIR="$PWD/apps/ui/dist" \
    TRUCKBED__METADATA__TMDB_ENABLED=false TRUCKBED__PLAYBACK__HISTORY_MIN_SECONDS=0 \
        "${CARGO_TARGET_DIR:-target}/debug/truckbed-server" \
        --config-dir "$dir/config" --data-dir "$dir/data" --cache-dir "$dir/cache" >"$dir/server.log" 2>&1 &
    pid=$!
    SERVERS+=("$pid")
    for _ in $(seq 1 100); do
        if curl -sf "http://127.0.0.1:$port/health" >/dev/null; then return 0; fi
        kill -0 "$pid" 2>/dev/null || { echo "the $1 server ended before it answered on port $port:" >&2; cat "$dir/server.log" >&2; return 1; }
        sleep 0.2
    done
    echo "the $1 server didn't answer /health on port $port within 20 s:" >&2
    cat "$dir/server.log" >&2
    return 1
}
cleanup() {
    local status=$? pid log name
    for pid in "${SERVERS[@]}"; do kill "$pid" 2>/dev/null || true; done
    for pid in "${SERVERS[@]}"; do wait "$pid" 2>/dev/null || true; done
    # Keep the servers' side of a failed run (scan, decisions, errors) for diagnosis.
    if [ "$status" -ne 0 ]; then
        for log in "$TMP"/*/server.log; do
            [ -f "$log" ] || continue
            name="$(basename "$(dirname "$log")")"
            if [ "$name" = main ]; then name=e2e-server-failed.log; else name="e2e-server-$name-failed.log"; fi
            cp "$log" "/state/$name" 2>/dev/null || true
            echo "server log: dev/state/$name" >&2
        done
    fi
    rm -rf "$TMP"
}
trap cleanup EXIT

start_server main "$PORT" || exit 1

# First-run setup, then a session for the API calls below (the tests sign in through the UI;
# tests/setup.firstrun.spec.ts goes through the setup itself there).
TOKEN="$(cat "$TMP/main/config/setup-token")"
curl -sf -X POST "$BASE/api/v1/setup" -H 'content-type: application/json' \
    -d "{\"setupToken\":\"$TOKEN\",\"username\":\"$E2E_USER\",\"password\":\"$E2E_PASSWORD\",\"displayName\":\"E2E Admin\"}" >/dev/null
JAR="$TMP/cookies"
sign_in() {
    curl -sf -c "$JAR" -X POST "$BASE/api/v1/auth/login" -H 'content-type: application/json' \
        -d "{\"username\":\"$E2E_USER\",\"password\":\"$E2E_PASSWORD\"}" >/dev/null
}
sign_in
api() { curl -sf -b "$JAR" -H 'content-type: application/json' "$@"; }
api -X POST "$BASE/api/v1/libraries" -d "{\"name\":\"Movies\",\"kind\":\"movies\",\"paths\":[\"$MEDIA/movies\"]}" >/dev/null
api -X POST "$BASE/api/v1/libraries" -d "{\"name\":\"Shows\",\"kind\":\"shows\",\"paths\":[\"$MEDIA/tv\"]}" >/dev/null
api -X POST "$BASE/api/v1/libraries" -d "{\"name\":\"Catalog\",\"kind\":\"movies\",\"paths\":[\"$MEDIA/many\"]}" >/dev/null
# One viewer per tier for the browse tests (tests/browse.spec.ts): they change remembered
# preferences, which must not leak into other tiers' runs.
for tier in xs md lg tv; do
    api -X POST "$BASE/api/v1/users" -d "{\"username\":\"viewer-$tier\",\"password\":\"$E2E_PASSWORD\"}" >/dev/null
done
scanned=
# On a quiet machine this takes a few seconds. The limit is for one busy with other builds, where
# the scan and the index share the processors with them.
for _ in $(seq 1 1500); do
    activity="$(api "$BASE/api/v1/libraries/activity")"
    # Scanned, and every file read by the library index (tests play and seek them).
    case "$activity" in *'"queued":[]'*'"state":"done"'*) case "$activity" in *'"running":{'*) ;; *) scanned=1; break ;; esac ;; esac
    sleep 0.2
done
[ -n "$scanned" ] || { echo "the sample libraries weren't scanned and indexed within 5 minutes: $activity" >&2; exit 1; }

mkdir -p /state/screens/e2e /state/playwright-flaky
# What earlier runs kept of failed tries, once it is older than 14 days.
find /state/playwright-flaky -mindepth 1 -maxdepth 1 -type d -mmin "+$((14 * 24 * 60))" -exec rm -rf -- {} +
run="full run"
if [ "${#ARGS[@]}" -gt 0 ]; then
    run=narrowed
    [ "$E2E_FULL_RUN" != 1 ] || run="narrowed, by a full run's rules"
fi
echo "==> Playwright (axe + screenshots), $run"
# Playwright's own Chromium, cached in the container's HOME (/state/home).
pnpm --filter @truckbed/ui exec playwright install chromium >/dev/null
# A narrowed run may match nothing in one phase; it must match something in one of them.
EMPTY_OK=()
[ "${#ARGS[@]}" -eq 0 ] || EMPTY_OK=(--pass-with-no-tests)
PHASES=()
# One phase: its projects, the run's arguments, its own results and JSON report
# (apps/ui/playwright.config.ts reads E2E_PHASE).
phase() {
    local name="$1" status=0
    shift
    PHASES+=("$name")
    rm -f "/state/playwright-report-$name.json"
    E2E_PHASE="$name" pnpm --filter @truckbed/ui exec playwright test "$@" "${EMPTY_OK[@]}" "${ARGS[@]}" || status=$?
    [ "$status" -ne 0 ] || [ "$(matched "$name")" -gt 0 ] || echo "no test in this phase matches: ${ARGS[*]}"
    # The first-run servers are thrown away with their one test.
    [ "$name" = firstrun ] || end_playbacks "$name" || status=1
    return "$status"
}
# Ends the playbacks a phase left on the shared server, and remembers each for the list at the end:
# every playback ends with the test that started it (apps/ui/tests/test.ts), and one that doesn't
# can hold one of the server's four conversions, which the tests after it are then refused. Test
# users are named after their tests. Fails when it can't ask the server, or one still plays.
LEFT="$TMP/playbacks-left"
: >"$LEFT"
end_playbacks() {
    local playing id
    # A new sign-in: a test may have ended the admin's other sessions.
    sign_in && playing="$(api "$BASE/api/v1/playback")" || { echo "couldn't ask the server what still plays after phase $1" >&2; return 1; }
    [ "$playing" != "[]" ] || return 0
    jq -r --arg phase "$1" '.[] | [$phase, .username, "\([.seriesTitle, .itemTitle] | map(values) | join(", ")), \(.mode) (\(.rendition)), \(.state), started \(now - .startedAt / 1000 | round) s before the phase ended"] | @tsv' <<<"$playing" >>"$LEFT" || return 1
    # One that has ended by itself since is refused with a 404; the answer after the loop counts.
    for id in $(jq -r '.[].id' <<<"$playing"); do api -X POST "$BASE/api/v1/playback/$id/stop" -d '{}' || true; done
    playing="$(api "$BASE/api/v1/playback")" && [ "$playing" = "[]" ] || { echo "a playback left after phase $1 couldn't be ended: ${playing:-no answer}" >&2; return 1; }
}
# How many tests the phases given matched, and how many of those ran (all but the skipped), from
# their JSON reports (none without one).
matched() { tests '.expected + .flaky + .unexpected + .skipped' "$@"; }
ran() { tests '.expected + .flaky + .unexpected' "$@"; }
tests() {
    local counted="$1" name report total=0
    shift
    for name in "$@"; do
        report="/state/playwright-report-$name.json"
        [ ! -f "$report" ] || total=$((total + $(jq ".stats | $counted" "$report")))
    done
    echo "$total"
}
# Lists the tests that passed only on their second try, from the reports of the phases that ran, and
# the playbacks left: in one block here and in the last run's file, as a line each in the log, and as
# warnings in CI. Copies each failed try's results out of the folder that the next run empties. Fails
# only when it can't.
list_flaky() {
    local commit reports=() name
    commit="$(git rev-parse --short HEAD 2>/dev/null)" || commit=-
    for name in "${PHASES[@]}"; do reports+=("/state/playwright-report-$name.json"); done
    node - "$commit" "$LEFT" "/state/playwright-flaky/$(date +%Y%m%d-%H%M%S)" "${reports[@]}" <<'JS'
const { appendFileSync, cpSync, existsSync, readFileSync, writeFileSync } = require("node:fs");
const path = require("node:path");
const [commit, left, kept, ...reports] = process.argv.slice(2);
const LOG = "/state/e2e-flaky.log";
/** What stands in the place of `file:line` for a playback left. */
const PLAYBACK = "playback left";
const onHost = (file) => file.replace(/^\/state\//, "dev/state/");
const oneLine = (text) => text.replace(/\s+/g, " ").trim();
/** The lines of a tab-separated file, none when it isn't there. */
const rowsOf = (file) => (existsSync(file) ? readFileSync(file, "utf8") : "").split("\n").filter(Boolean).map((line) => line.split("\t"));
const count = (n, what) => `${n} ${what}${n === 1 ? "" : "s"}`;

/** A suite's tests, each with its place and its title, after those of the describes around it. */
const testsOf = (suite, around = []) => [
  ...(suite.specs ?? []).flatMap((spec) => spec.tests.map((test) => ({ ...test, place: `${spec.file}:${spec.line}`, title: oneLine([...around, spec.title].join(" › ")) }))),
  ...(suite.suites ?? []).flatMap((inner) => testsOf(inner, [...around, inner.title])),
];

/** The tests of a report that passed on their second try, each with where its failed one is kept. */
function secondTries(file) {
  const { config, suites } = JSON.parse(readFileSync(file, "utf8"));
  const { outputDir } = config.projects[0];
  // In a serial group a test that passed runs again with one that failed: "flaky" may be a pass, then a failure.
  const passedLate = ({ status, results, expectedStatus }) => status === "flaky" && results.at(-1).status === expectedStatus;
  return suites
    .flatMap((suite) => testsOf(suite))
    .filter(passedLate)
    .map(({ projectName, place, title, results, expectedStatus }) => {
      const failed = results.find((result) => result.status !== expectedStatus);
      const folder = failed.attachments.map((a) => path.relative(outputDir, a.path ?? "").split(path.sep)[0]).find((name) => name && name !== "..");
      if (folder) cpSync(path.join(outputDir, folder), path.join(kept, folder), { recursive: true });
      return { where: projectName, place, title, more: folder ? `its failed try: ${onHost(path.join(kept, folder))}` : "its failed try left no files" };
    });
}

// A test is the same one at every tier, and when its line has moved. A playback is by its user, without
// what makes the name unique (apps/ui/tests/unique.ts).
const same = (place, title) => (place === PLAYBACK ? title.replace(/(-\d+)+-[0-9a-z]{8,}:.*|:.*/, "") : `${place.replace(/:\d+$/, "")}\t${title}`);
const earlier = rowsOf(LOG);
const tests = reports.filter(existsSync).flatMap(secondTries);
const playbacks = rowsOf(left).map(([phase, user, how]) => ({ where: phase, place: PLAYBACK, title: `user ${user}: ${how}`, more: "the run ended it; what should have: apps/ui/tests/test.ts" }));
const found = [...tests, ...playbacks].map((entry) => ({
  ...entry,
  before: earlier.filter(([, , , place, title]) => same(place, title) === same(entry.place, entry.title)).length,
}));

const said = `${count(tests.length, "browser test")} passed only on a second try, ${count(playbacks.length, "playback")} left on the shared server`;
const block = found.length === 0 ? `${said}.\n` : `\
\x1b[1;33m${"=".repeat(100)}
  ${said}.
  That doesn't fail the run, but what is on the list twice is fixed, or its test deleted
  (docs/decisions.md, "Twice on the list").
${"=".repeat(100)}\x1b[0m
${found.map(({ where, place, title, more, before }) => `
  ${where}  ${place}  ${title}
      ${before === 0 ? "not on the list before this run" : `on the list ${before === 1 ? "once" : `${before} times`} before this run`}
      ${more}`).join("\n")}

  The list: ${onHost(LOG)}
\x1b[1;33m${"=".repeat(100)}\x1b[0m
`;
const time = new Date().toISOString();
appendFileSync(LOG, found.map(({ where, place, title }) => `${[time, commit, where, place, title].join("\t")}\n`).join(""));
writeFileSync("/state/e2e-flaky-last-run.txt", block);
process.stdout.write(`\n${block}`);
if (process.env.CI) {
  const escaped = (text) => text.replace(/%/g, "%25").replace(/\r/g, "%0D").replace(/\n/g, "%0A");
  for (const { where, place, title, before } of found) console.log(`::warning title=${place === PLAYBACK ? "Playback left on the shared server" : "Passed only on a second try"}::${escaped(`${where} ${place} ${title} (on the list before: ${before})`)}`);
}
JS
}
# The servers of the firstrun projects (apps/ui/playwright.config.ts): setting a server up works
# once, so each project has its own. The spec gets their addresses and setup tokens.
firstrun_servers() {
    start_server firstrun "$((PORT + 1))" && start_server firstrun-xs "$((PORT + 2))" || return
    export E2E_FIRSTRUN_BASE="http://127.0.0.1:$((PORT + 1))" E2E_FIRSTRUN_XS_BASE="http://127.0.0.1:$((PORT + 2))"
    E2E_FIRSTRUN_TOKEN="$(cat "$TMP/firstrun/config/setup-token")" || return
    E2E_FIRSTRUN_XS_TOKEN="$(cat "$TMP/firstrun-xs/config/setup-token")" || return
    export E2E_FIRSTRUN_TOKEN E2E_FIRSTRUN_XS_TOKEN E2E_MEDIA="$MEDIA"
}
failed=()
case " ${ARGS[*]} " in
    *" --project"*)
        # The caller picked the projects: one run, as asked. No other phase can match, so
        # Playwright itself fails when nothing does.
        echo "==> Playwright: the projects given"
        EMPTY_OK=()
        case "${ARGS[*]}" in *firstrun*) firstrun_servers ;; esac
        phase all || failed+=("the projects given")
        ;;
    *)
        # The tier projects in parallel, then the tests that change the shared server, one at
        # a time, then the first run of new servers. Every phase runs even when one before it
        # fails, so one push shows every failure.
        echo "==> Playwright phase 1: tiers (xs, md, lg, tv, and logic)"
        phase tiers --project=xs --project=md --project=lg --project=tv --project=logic || failed+=("phase tiers")
        echo "==> Playwright phase 2: alone (*.alone.spec.ts, one test at a time)"
        phase alone --project=alone || failed+=("phase alone")
        echo "==> Playwright phase 3: firstrun (*.firstrun.spec.ts, servers nobody has set up)"
        { firstrun_servers && phase firstrun --project=firstrun --project=firstrun-xs --workers=1; } || failed+=("phase firstrun")
        ;;
esac
list_flaky || failed+=("the list of second tries and playbacks left")
if [ "$E2E_FULL_RUN" = 1 ]; then
    runs="$(ran "${PHASES[@]}")"
    echo "browser suite: $runs test runs, ceiling $CEILING"
    if [ "$runs" -gt "$CEILING" ]; then
        echo "the browser suite is $((runs - CEILING)) test runs over its ceiling of $CEILING: merge or remove tests, or run some at fewer tiers (ROUTED in apps/ui/playwright.config.ts). Or ask the owner to raise CEILING in dev/scripts/ui-e2e.sh." >&2
        failed+=("the ceiling on test runs")
    fi
fi
if [ "${#failed[@]}" -gt 0 ]; then
    printf 'failed: %s\n' "${failed[@]}" >&2
    exit 1
fi
if [ "${#ARGS[@]}" -gt 0 ] && [ "$(matched "${PHASES[@]}")" -eq 0 ]; then
    echo "no test matches: ${ARGS[*]}" >&2
    exit 1
fi
