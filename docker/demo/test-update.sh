#!/usr/bin/env bash
# Runs update.sh through its paths without Docker, a network or a clone.
#
#   docker/demo/test-update.sh
#
# Each case gets a throwaway copy of the folders update.sh works in, with stand-ins for docker, git,
# curl, flock, sleep and dev/demo/build-library.sh. A stand-in writes what it was asked to one log,
# answers as the case set it up, and plays the part of the server's files (the database, its copies)
# where that matters. jq is the real one. A case names the calls it expects, in order, and the exit
# status; anything else is a failure, and so is a call no stand-in knows. Nothing is pulled, started
# or fetched. Runs on the host and in the dev image, as a user who isn't root.
set -euo pipefail
export LC_ALL=C

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
[ "$(id -u)" != 0 ] || { echo "test-update: root may write everywhere, so one case can't run as root" >&2; exit 1; }
for tool in jq flock timeout; do
    command -v "$tool" >/dev/null || { echo "test-update: $tool is needed, and it isn't installed" >&2; exit 1; }
done

T="$(mktemp -d)"
trap 'chmod -R u+rwX -- "$T"; rm -rf -- "$T"' EXIT

# What the stand-ins know, under names update.sh doesn't use: a variable it sets would reach them
# changed. The image's name and the port aren't compose.yaml's: update.sh has to ask.
export T CLONE="$T/clone" SET="$T/set" LOG="$T/log"
export FAKE_IMAGE=registry.example.org/demo:edge FAKE_PORT=18420
OLD="sha256:$(printf 'a%.0s' {1..64})" NEW="sha256:$(printf 'b%.0s' {1..64})" LAST="sha256:$(printf 'c%.0s' {1..64})"
COMMIT_OLD="$(printf 'd%.0s' {1..40})" COMMIT_NEW="$(printf 'e%.0s' {1..40})"
REAL_FLOCK="$(command -v flock)"
export OLD NEW LAST COMMIT_OLD COMMIT_NEW REAL_FLOCK
DEMO="$CLONE/docker/demo"
STATE="$DEMO/state"
DATABASE="$STATE/config/truckbed.db"
export DATABASE

# ---- the stand-ins ----------------------------------------------------------------------------

mkdir -p "$T/bin" "$T/tmp"
stand_in() { # stand_in <name>, the script on stdin
    { echo '#!/usr/bin/env bash'; echo 'set -euo pipefail'; cat "$T/cut-off"; cat; } >"$T/bin/$1"
    chmod +x "$T/bin/$1"
}
# The power goes at the call $SET/cut-at names, once: update.sh is killed before the call does anything.
cat >"$T/cut-off" <<'EOF'
cut_off() { # cut_off <this call>
    [ "$(cat "$SET/cut-at" 2>/dev/null)" = "$1" ] || return 0
    rm "$SET/cut-at"
    kill -KILL "$(cat "$SET/pid")"
    exit 1
}
EOF

# docker: $SET/tag is the image the name points to, $SET/running the one the server runs from (no
# file: no server), $SET/commit-<id> an image's label (no file: no such image; empty: no label). With
# $SET/other-ids a container names its image in another way than the image names itself.
stand_in docker <<'EOF'
log() { echo "docker $*" >>"$LOG"; }
no() { echo "stand-in docker: $*" >&2; exit 1; }
database() { [ ! -e "$DATABASE" ] || echo "    the database: $(cat "$DATABASE")$([ ! -e "$DATABASE-wal" ] || echo ', and a -wal file')" >>"$LOG"; }

if [ "$1" = compose ] && [ "$2" != version ]; then
    [ "$2 $3" = "-f $CLONE/docker/demo/compose.yaml" ] || { log "$*  <- not with -f and the compose file"; exit 99; }
    shift 3
    call="$*"
    set -- compose "$@"
else
    call="$*"
fi
case "$1" in compose) [ "${2:-}" = version ] || call="compose $call" ;; esac
log "$call"
cut_off "$call"

case "$call" in
    'compose version') ;;
    'compose ps --quiet truckbed')
        [ ! -e "$SET/fail-ps" ] || no "can't reach the daemon"
        [ ! -e "$SET/running" ] || echo demo-container
        ;;
    'inspect --format {{.Image}} demo-container') echo "$([ ! -e "$SET/other-ids" ] || echo other-id-of-)$(cat "$SET/running")" ;;
    'compose --profile prepare config --format json')
        jq -n --arg image "$FAKE_IMAGE" --arg port "$FAKE_PORT" '{services: {
            truckbed: {image: $image, ports: [{host_ip: "127.0.0.1", target: 8420, published: $port}]},
            prepare: {image: $image, command: ["truckbed-server", "prepare", "/films", "/series"]}}}'
        ;;
    "pull --quiet $FAKE_IMAGE")
        [ ! -e "$SET/fail-pull" ] || no "the registry doesn't answer"
        cp "$SET/registry" "$SET/tag"
        [ ! -e "$SET/interrupt-pull" ] || kill -TERM "$(cat "$SET/pid")"
        ;;
    'image inspect '*)
        id="${3#other-id-of-}"
        [ "$id" != "$FAKE_IMAGE" ] || id="$(cat "$SET/tag")"
        [ -e "$SET/commit-$id" ] || no "no such image"
        jq -n --arg id "$id" --arg commit "$(cat "$SET/commit-$id")" '[{Id: $id, Config: {Labels:
            (if $commit == "" then null else {"org.opencontainers.image.revision": $commit} end)}}]'
        ;;
    'compose --profile prepare run --rm -T prepare')
        echo "    held to ${DEMO_PREPARE_CPUS-nothing} processors, from $(cat "$SET/tag")" >>"$LOG"
        [ ! -e "$SET/fail-prepare" ] || exit 1
        [ ! -e "$SET/interrupt-prepare" ] || kill -TERM "$(cat "$SET/pid")"
        ;;
    'compose --profile prepare run --rm -T prepare truckbed-server prepare /films /series --prune')
        [ ! -e "$SET/fail-prune" ] || exit 1
        ;;
    'compose up -d --wait --wait-timeout '*)
        # A lock that is free here was lost on the way.
        ! "$REAL_FLOCK" -n "$CLONE/docker/demo/state/update.lock" true || echo "    THE LOCK IS FREE" >>"$LOG"
        database
        # Whether this start swaps: a server that runs from the image already is left as it is.
        swaps=''
        [ "$(cat "$SET/running" 2>/dev/null)" = "$(cat "$SET/tag")" ] || swaps=1
        cp "$SET/tag" "$SET/running"
        if [ "$(cat "$SET/tag")" = "$NEW" ]; then
            [ -e "$CLONE/docker/demo/state/swapping" ] || echo "    WITHOUT A MARKER" >>"$LOG"
            # The new server: it copies the database once for each number in $SET/copies, and changes it.
            minutes=1
            for number in $([ -z "$swaps" ] || cat "$SET/copies" 2>/dev/null); do
                cp "$DATABASE" "$DATABASE.schema-$number"
                touch -d "@$(($(date +%s) + 60 * minutes))" "$DATABASE.schema-$number"
                echo "changed by the new server, past $number" >"$DATABASE"
                minutes=$((minutes + 1))
            done
            echo wal >"$DATABASE-wal"
            echo shm >"$DATABASE-shm"
            [ ! -e "$SET/no-swap" ] || echo "$OLD" >"$SET/running"
            [ ! -e "$SET/fail-up" ] || no "the container is unhealthy"
        else
            [ ! -e "$SET/fail-up-again" ] || no "the container is unhealthy"
        fi
        ;;
    'compose logs --no-color --tail 5000 truckbed')
        [ ! -e "$SET/fail-logs" ] || no "the log can't be read"
        echo "the log of $(cat "$SET/running")"
        echo "and what it says on the other stream" >&2
        ;;
    'compose stop truckbed')
        [ ! -e "$SET/fail-stop" ] || no "it doesn't stop"
        rm -f "$SET/running"
        ;;
    "tag $OLD $FAKE_IMAGE")
        [ ! -e "$SET/fail-tag" ] || no "can't tag"
        echo "$2" >"$SET/tag"
        ;;
    'image rm '*)
        [ -e "$SET/commit-$3" ] || no "no such image"
        rm "$SET/commit-$3"
        ;;
    *) echo "    NO STAND-IN KNOWS THIS CALL" >>"$LOG"; exit 98 ;;
esac
EOF

# git: checking a commit out puts that commit's update.sh in place, which says so when it runs.
stand_in git <<'EOF'
echo "git $*" >>"$LOG"
case "$*" in
    'fetch --quiet') [ ! -e "$SET/fail-fetch" ] ;;
    "checkout --quiet --detach $COMMIT_OLD" | "checkout --quiet --detach $COMMIT_NEW")
        [ "$PWD" = "$CLONE" ] || { echo "    NOT IN THE CLONE" >>"$LOG"; exit 98; }
        [ ! -e "$SET/fail-checkout-$4" ] || { echo "stand-in git: your local changes would be overwritten" >&2; exit 1; }
        script="$CLONE/docker/demo/update.sh"
        rm -f "$script"
        [ ! -e "$SET/no-script-$4" ] || exit 0
        {
            echo '#!/usr/bin/env bash'
            echo "echo \"update.sh of $4\${*:+ \$*}\" >>\"\$LOG\""
            # The lock has to come along: free for a moment, another run could take it.
            echo '[ "$#" = 0 ] || ! "$REAL_FLOCK" -n "$CLONE/docker/demo/state/update.lock" true || echo "    THE LOCK IS FREE" >>"$LOG"'
            cat "$T/update.sh"
        } >"$script"
        chmod +x "$script"
        ;;
    *) echo "    NO STAND-IN KNOWS THIS CALL" >>"$LOG"; exit 98 ;;
esac
EOF

# flock: the real one, so that a lock somebody holds is held.
stand_in flock <<'EOF'
echo "flock $*" >>"$LOG"
exec "$REAL_FLOCK" "$@"
EOF

# sleep: at once. A wait that has no limit ends here.
stand_in sleep <<'EOF'
echo "sleep $*" >>"$LOG"
[ "$(grep -c '^sleep' "$LOG")" -le 200 ] || { echo "    WAITED FOR TOO LONG" >>"$LOG"; exit 98; }
EOF

# curl: the new server. $SET/<name> with a status in it answers that call with it; $SET/busy-<call>
# holds how often the call is answered with the code in $SET/busy-code, and the status in
# $SET/busy-status (503 without the file).
stand_in curl <<'EOF'
method=GET address='' limit='' range='' data='' token='' body=/dev/null headers=/dev/null
while [ "$#" -gt 0 ]; do
    case "$1" in
        --silent | --show-error | --) ;;
        --noproxy | --connect-timeout | --write-out) shift ;;
        --max-time) limit="$2"; shift ;;
        --request) method="$2"; shift ;;
        --range) range="$2"; shift ;;
        --data) data="$2"; shift ;;
        --output) body="$2"; shift ;;
        --dump-header) headers="$2"; shift ;;
        --header) case "$2" in 'Authorization: Bearer '*) token="${2#Authorization: Bearer }" ;; esac; shift ;;
        http://127.0.0.1:"$FAKE_PORT"/*) address="${1#http://127.0.0.1:"$FAKE_PORT"}" ;;
        *) echo "curl: NO STAND-IN KNOWS $1" >>"$LOG"; exit 98 ;;
    esac
    shift
done
echo "curl $method $address${range:+ bytes $range}" >>"$LOG"
[ -n "$limit" ] || echo "    WITHOUT A TIME LIMIT" >>"$LOG"
cut_off "$method $address"
[ "$address" = /api/v1/auth/demo ] || [ "$token" = visitor-token ] || { echo "    WITHOUT THE TOKEN" >>"$LOG"; exit 98; }

answer() { # answer <status> <body>
    printf 'HTTP/1.1 %s\r\ncontent-type: application/json\r\n%s\r\n' "$1" "${after:+retry-after: $after$'\r\n'}" >"$headers"
    printf '%s' "$2" >"$body"
    printf '%s' "$1"
    exit 0
}
busy() { # busy <call> <seconds>: whether the server has no place, this time
    local left
    left="$(cat "$SET/busy-$1" 2>/dev/null)" || return 0
    [ "$left" -gt 0 ] || return 0
    echo "$((left - 1))" >"$SET/busy-$1"
    after="$2" answer "$(cat "$SET/busy-status" 2>/dev/null || echo 503)" "{\"code\":\"$(cat "$SET/busy-code")\",\"message\":\"no place\"}"
}
status() { cat "$SET/status-$1" 2>/dev/null || echo "$2"; }
# What the library workers do: the first line of $SET/activity, which goes unless it is the last. Without
# the file no scan is queued or running. Files are still read for their tracks either way.
activity() {
    local now='{"running":null,"queued":[],"index":{"state":"running","files":4,"analyzed":1}}'
    if [ -e "$SET/activity" ]; then
        now="$(head -n 1 "$SET/activity")"
        [ "$(wc -l <"$SET/activity")" = 1 ] || sed -i 1d "$SET/activity"
    fi
    echo "$now"
}

film=/api/v1/playback/session-1
case "$method $address" in
    'POST /api/v1/auth/demo')
        jq -e type <<<"$data" >/dev/null
        busy enter 60
        answer "$(status enter 200)" '{"token":"visitor-token","user":{"id":7}}'
        ;;
    'GET /api/v1/libraries/activity') answer "$(status activity 200)" "$(activity)" ;;
    'GET /api/v1/libraries') answer 200 "$(cat "$SET/libraries")" ;;
    'GET /api/v1/libraries/1/items?limit=500&offset=0')
        answer 200 '{"total":3,"offset":0,"limit":500,"items":[{"id":11,"kind":"movie"},{"id":12,"kind":"movie"}]}' ;;
    'GET /api/v1/libraries/1/items?limit=500&offset=2')
        answer 200 '{"total":3,"offset":2,"limit":500,"items":[{"id":13,"kind":"movie"}]}' ;;
    'GET /api/v1/libraries/2/items?limit=500&offset=0')
        answer 200 '{"total":1,"offset":0,"limit":500,"items":[{"id":20,"kind":"series"}]}' ;;
    'GET /api/v1/items/20/children') answer 200 '[{"id":21,"kind":"season"}]' ;;
    'GET /api/v1/items/21/children') answer 200 '[{"id":22,"kind":"episode"}]' ;;
    'POST /api/v1/items/11/playback')
        # As the web player in Chromium asks: its capabilities, a 1080p screen, no quality picked.
        jq -e --slurpfile shapes "$CLONE/crates/server/src/prepare-shapes.json" '. == {preferredMaxHeight: 1080,
            capabilities: ($shapes[0].capabilities[] | select(.name == "chromium") | .capabilities)}
            and .capabilities.maxHeight == null and .capabilities.maxBitrate == null' <<<"$data" >/dev/null \
            || echo "    NOT AS THE WEB PLAYER ASKS: $data" >>"$LOG"
        busy playback 30
        if [ -e "$SET/direct" ]; then
            answer 200 '{"mode":"direct","sessionId":"session-1","url":"/api/v1/items/11/stream?fileId=110&session=session-1"}'
        fi
        answer "$(status playback 200)" "{\"mode\":\"remux\",\"sessionId\":\"session-1\",\"url\":\"$film/master.m3u8\"}"
        ;;
    'GET /api/v1/items/11/stream?fileId=110&session=session-1') answer "$(status stream 206)" film ;;
    "GET $film/master.m3u8")
        answer 200 $'#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-STREAM-INF:BANDWIDTH=8\nsource/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=2\nlow/index.m3u8\n' ;;
    "GET $film/source/index.m3u8")
        answer 200 $'#EXTM3U\n#EXT-X-MAP:URI="init.mp4"\n#EXTINF:6.0,\n0.m4s\n#EXTINF:6.0,\n1.m4s\n#EXT-X-ENDLIST\n' ;;
    "GET $film/source/init.mp4") answer 200 init ;;
    "GET $film/source/0.m4s")
        if [ -e "$SET/interrupt" ]; then kill -TERM "$(cat "$SET/pid")"; exit 28; fi
        [ ! -e "$SET/stalls" ] || { printf 200; exit 28; }
        [ ! -e "$SET/no-bytes" ] || answer 200 ''
        answer "$(status segment 200)" segment
        ;;
    "DELETE $film") answer 204 '' ;;
    'GET /api/v1/items/11')
        answer 200 '{"files":[{"id":110,"streams":[{"index":0,"kind":"video"},{"index":2,"kind":"subtitle"},{"index":3,"kind":"subtitle"}],"externalSubtitles":[{"id":5}]}]}' ;;
    'GET /api/v1/items/11/files/110/subtitles/s2.vtt') answer "$(status subtitle 200)" WEBVTT ;;
    # A track of images has no text to fetch.
    'GET /api/v1/items/11/files/110/subtitles/s3.vtt') answer 422 '{"code":"image_subtitle","message":"images"}' ;;
    'GET /api/v1/items/11/files/110/subtitles/x5.vtt') answer 200 WEBVTT ;;
    'GET /api/v1/items/12' | 'GET /api/v1/items/13') answer 200 '{"files":[{"id":120,"streams":[],"externalSubtitles":[]}]}' ;;
    'GET /api/v1/items/22') answer 200 '{"files":[{"id":220,"streams":[{"index":2,"kind":"subtitle"}],"externalSubtitles":[]}]}' ;;
    'GET /api/v1/items/22/files/220/subtitles/s2.vtt') answer 200 WEBVTT ;;
    *) echo "    NO STAND-IN KNOWS THIS CALL" >>"$LOG"; exit 98 ;;
esac
EOF

# build-library.sh: it is run by its path in the clone, so begin puts it there.
stand_in build-library.sh <<'EOF'
echo "build-library.sh $*" >>"$LOG"
cut_off "build-library.sh $*"
case "$*" in
    'docker/demo/state/media --films') [ ! -e "$SET/fail-library" ] ;;
    'docker/demo/state/media --films --offline --prune')
        [ ! -e "$CLONE/docker/demo/state/swapping" ] || echo "    AFTER THE SWAP WAS MARKED" >>"$LOG"
        [ ! -e "$SET/fail-library-prune" ]
        ;;
    *) echo "    NO STAND-IN KNOWS THIS CALL" >>"$LOG"; exit 98 ;;
esac
EOF
mv "$T/bin/build-library.sh" "$T/"

# ---- the cases --------------------------------------------------------------------------------

begun=0 failed=0 name='' wrong=()

# A clone at the old image's commit, its server running, and a newer image in the registry.
begin() { # begin <the case's name>
    name="$1" wrong=()
    begun=$((begun + 1))
    rm -rf -- "$CLONE" "$SET"
    mkdir -p "$SET" "$STATE/config" "$STATE/media" "$CLONE/dev/demo" "$CLONE/crates/server/src"
    cp "$HERE/update.sh" "$T/update.sh"
    cp "$HERE/update.sh" "$HERE/compose.yaml" "$DEMO/"
    cp "$ROOT/crates/server/src/prepare-shapes.json" "$CLONE/crates/server/src/"
    cp "$T/build-library.sh" "$CLONE/dev/demo/"
    printf 'TRUCKBED__SERVER__NAME=TruckBed demo\n# DEMO_PREPARE_CPUS=9\nDEMO_PREPARE_CPUS=1.5\n' >"$DEMO/local.env"
    echo "$OLD" >"$SET/running"
    echo "$OLD" >"$SET/tag"
    echo "$NEW" >"$SET/registry"
    echo "$COMMIT_OLD" >"$SET/commit-$OLD"
    echo "$COMMIT_NEW" >"$SET/commit-$NEW"
    : >"$SET/commit-$LAST"
    echo '[{"id":1,"kind":"movies"},{"id":2,"kind":"shows"}]' >"$SET/libraries"
    echo "before the update" >"$DATABASE"
    chmod 600 "$DATABASE"
    # What an update last week left.
    echo "last week's" >"$DATABASE.schema-7"
    touch -d '7 days ago' "$DATABASE.schema-7"
    : >"$LOG"
}

run() { # run <expected status>, the expected calls on stdin
    local expected status=0 started ended
    expected="$(cat)"
    : >"$LOG"
    started="$(date +%s)"
    # The process keeps its number across exec, so the stand-ins can find it. Bash's own word on a killed
    # one is left out, and the temporary files it leaves go with this test's.
    # shellcheck disable=SC2016
    {
        env -u DEMO_PREPARE_CPUS TMPDIR="$T/tmp" PATH="${CASE_PATH:-$T/bin:$PATH}" "$BASH" -c 'echo $$ >"$SET/pid"; exec "$1"' run "$DEMO/update.sh" \
            2>&1 </dev/null | ${READER:-cat} >"$T/output" || status="${PIPESTATUS[0]}"
    } 2>/dev/null
    ended="$(date +%s)"
    [ "$status" = "$1" ] || wrong+=("it ended with status $status, not $1")
    # The time the run began, as an argument, is one between the two taken here.
    local at line calls=''
    while IFS= read -r line; do
        if [[ "$line" =~ ^(update\.sh\ of\ .*)\ ([0-9]+)$ ]]; then
            at="${BASH_REMATCH[2]}" line="${BASH_REMATCH[1]} <not when it began: $at>"
            [ "$at" -lt "$started" ] || [ "$at" -gt "$ended" ] || line="${line% <*} <when it began>"
        fi
        calls+="$line"$'\n'
    done <"$LOG"
    diff -u --label expected --label called <(printf '%s\n' "$expected" | sed '/^$/d') <(named "$calls" | sed '/^$/d') >"$T/diff" \
        || wrong+=("the calls differ:"$'\n'"$(cat "$T/diff")")
}
# The long ids by name.
named() {
    sed -e "s/$COMMIT_OLD/OLD-COMMIT/g" -e "s/$COMMIT_NEW/NEW-COMMIT/g" \
        -e "s/$OLD/OLD-IMAGE/g" -e "s/$NEW/NEW-IMAGE/g" -e "s/$LAST/LAST-IMAGE/g" <<<"$1"
}

holds() { # holds <file> <content>
    local content
    content="$(cat -- "$1" 2>/dev/null)" || { wrong+=("${1#"$CLONE"/} isn't there"); return 0; }
    [ "$content" = "$2" ] || wrong+=("${1#"$CLONE"/} holds \"$content\", not \"$2\"")
}
none() { local file; for file in "$@"; do [ ! -e "$file" ] || wrong+=("${file#"$CLONE"/} is there"); done; }
# The old server runs, the image's name is its image's again, and the next night tries again.
nothing_swapped() {
    holds "$SET/running" "$OLD"
    holds "$SET/tag" "$OLD"
    none "$STATE/hold" "$STATE/swapping"
}
# The run that was cut off left its marker: the image before, its commit and when it began.
marked() {
    [[ "$(cat "$STATE/swapping" 2>/dev/null)" =~ ^"$OLD $COMMIT_OLD "[0-9]+$ ]] \
        || wrong+=("docker/demo/state/swapping holds \"$(cat "$STATE/swapping" 2>&1 || true)\"")
}
# The run that was cut off began an hour ago, and the new server copied the database half an hour ago.
an_hour_later() {
    echo "$OLD $COMMIT_OLD $(($(date +%s) - 3600))" >"$STATE/swapping"
    touch -d '30 minutes ago' "$DATABASE.schema-33"
}
says() { # says <text>...: in the output
    local text
    for text in "$@"; do grep -qF -- "$text" "$T/output" || wrong+=("it doesn't say \"$text\""); done
}
# How to get back the films the update removed: in every hold.
REBUILD="dev/demo/build-library.sh docker/demo/state/media --films"
held_with() { # held_with <text>...: in state/hold, beside the two images, the failed server's log and REBUILD
    local text
    [ -e "$STATE/hold" ] || { wrong+=("docker/demo/state/hold isn't there"); return 0; }
    for text in "$OLD" "$NEW" "$(date +%Y-)" docker/demo/state/update-failed.log "$REBUILD" "$@"; do
        grep -qF -- "$text" "$STATE/hold" || wrong+=("docker/demo/state/hold doesn't say \"$text\"")
    done
    none "$STATE/swapping"
}

end() {
    if [ "${#wrong[@]}" = 0 ]; then
        echo "ok    $name"
    else
        failed=$((failed + 1))
        echo "FAIL  $name"
        printf '%s\n' "${wrong[@]}" "what it said:" "$(cat "$T/output")" | sed 's/^/      /'
    fi
    name=''
}

# The calls most cases share.
ASKED='docker compose version
flock -n 9
docker compose ps --quiet truckbed
docker inspect --format {{.Image}} demo-container
docker image inspect OLD-IMAGE
docker image inspect OLD-IMAGE
docker compose --profile prepare config --format json
docker pull --quiet registry.example.org/demo:edge
docker image inspect registry.example.org/demo:edge'
TAKEN="$ASKED
git fetch --quiet
git checkout --quiet --detach NEW-COMMIT
update.sh of NEW-COMMIT --after-checkout OLD-IMAGE OLD-COMMIT <when it began>
docker compose version
flock -n 9
docker compose --profile prepare config --format json
docker image inspect registry.example.org/demo:edge
build-library.sh docker/demo/state/media --films"
PREPARED="$TAKEN
docker compose --profile prepare run --rm -T prepare
    held to 1.5 processors, from NEW-IMAGE"
FOLLOWED="$PREPARED
build-library.sh docker/demo/state/media --films --offline --prune"
SWAPPED="$FOLLOWED
docker compose up -d --wait --wait-timeout 300
    the database: before the update"
STARTED="$SWAPPED
docker compose ps --quiet truckbed
docker inspect --format {{.Image}} demo-container
docker image inspect NEW-IMAGE"
LISTED='curl GET /api/v1/libraries
curl GET /api/v1/libraries/1/items?limit=500&offset=0
curl GET /api/v1/libraries/1/items?limit=500&offset=2
curl GET /api/v1/libraries/2/items?limit=500&offset=0
curl GET /api/v1/items/20/children
curl GET /api/v1/items/21/children'
SHOWN="curl POST /api/v1/auth/demo
curl GET /api/v1/libraries/activity
$LISTED"
ENTERED="$STARTED
$SHOWN"
PLAYED='curl POST /api/v1/items/11/playback
curl GET /api/v1/playback/session-1/master.m3u8
curl GET /api/v1/playback/session-1/source/index.m3u8
curl GET /api/v1/playback/session-1/source/init.mp4
curl GET /api/v1/playback/session-1/source/0.m4s'
SUBTITLES='curl GET /api/v1/items/11
curl GET /api/v1/items/11/files/110/subtitles/s2.vtt
curl GET /api/v1/items/11/files/110/subtitles/s3.vtt
curl GET /api/v1/items/11/files/110/subtitles/x5.vtt
curl GET /api/v1/items/12
curl GET /api/v1/items/13
curl GET /api/v1/items/22
curl GET /api/v1/items/22/files/220/subtitles/s2.vtt'
PRUNED='docker compose --profile prepare run --rm -T prepare truckbed-server prepare /films /series --prune'
# The server scans both libraries as it starts: asked three times, it isn't done yet.
SCANNING='{"running":null,"queued":[1,2],"index":{"state":"done"}}
{"running":{"libraryId":1,"phase":"metadata","done":0,"total":3},"queued":[2],"index":{"state":"done"}}
{"running":{"libraryId":2,"phase":"scanning","done":0,"total":1},"queued":[],"index":{"state":"done"}}
{"running":null,"queued":[],"index":{"state":"running"}}'
SCANNED="curl POST /api/v1/auth/demo
curl GET /api/v1/libraries/activity
sleep 5
curl GET /api/v1/libraries/activity
sleep 5
curl GET /api/v1/libraries/activity
sleep 5
curl GET /api/v1/libraries/activity
$LISTED"
# The calls after a pull that led to no swap: before the checkout, and after it.
NAMED_BACK='docker tag OLD-IMAGE registry.example.org/demo:edge'
WENT_BACK="git checkout --quiet --detach OLD-COMMIT
docker compose --profile prepare config --format json
$NAMED_BACK"
# The calls that put the image before back, with what the database holds when it starts, and the image
# that runs afterward where that isn't the one before.
put_back_with() {
    echo "docker compose logs --no-color --tail 5000 truckbed
docker compose stop truckbed
git checkout --quiet --detach OLD-COMMIT
docker compose --profile prepare config --format json
docker tag OLD-IMAGE registry.example.org/demo:edge
docker compose up -d --wait --wait-timeout 300
    the database: $1
docker compose ps --quiet truckbed
docker inspect --format {{.Image}} demo-container
docker image inspect ${2:-OLD-IMAGE}"
}
# The first calls of a run that finds the marker of one that was cut off.
RESUMED='update.sh of NEW-COMMIT
docker compose version
flock -n 9
docker compose ps --quiet truckbed
docker compose --profile prepare config --format json
docker image inspect registry.example.org/demo:edge'

begin "updates are held: nothing is done"
echo "the owner's words" >"$STATE/hold"
echo "a marker" >"$STATE/swapping"
run 0 <<<''
holds "$STATE/hold" "the owner's words"
holds "$STATE/swapping" "a marker"
says "docker/demo/state/hold" "delete"
end

begin "a tool is missing: it is named, and nothing is done"
mkdir -p "$SET/few"
for tool in bash env cat dirname git docker flock jq; do
    ln -s "$(PATH="$T/bin:$PATH" command -v "$tool")" "$SET/few/$tool"
done
CASE_PATH="$SET/few" run 1 <<<''
says "curl"
end

begin "another run holds the lock: left to it"
exec 8>"$STATE/update.lock"
"$REAL_FLOCK" -n 8
run 0 <<<'docker compose version
flock -n 9'
exec 8>&-
says "another"
end

begin "the demo isn't running: refused"
rm "$SET/running"
run 1 <<<'docker compose version
flock -n 9
docker compose ps --quiet truckbed'
says "isn't started" "docker/demo/compose.yaml"
none "$STATE/hold"
end

begin "the pull fails: nothing after it"
touch "$SET/fail-pull"
run 1 <<<"${ASKED%$'\n'*}"
none "$STATE/hold"
end

begin "the image is the running one: nothing to do"
echo "$OLD" >"$SET/registry"
run 0 <<<"$ASKED"
says "nothing new"
none "$STATE/hold" "$STATE/previous-image"
end

begin "the container names the running image in another way: still nothing to do"
echo "$OLD" >"$SET/registry"
touch "$SET/other-ids"
run 0 <<<"${ASKED/OLD-IMAGE/other-id-of-OLD-IMAGE}"
says "nothing new"
none "$STATE/hold" "$STATE/previous-image"
end

begin "the new image doesn't say its commit: refused, its name goes back"
: >"$SET/commit-$NEW"
run 1 <<<"$ASKED
$NAMED_BACK"
says "which commit"
nothing_swapped
end

begin "the database couldn't be put back: refused, the image's name goes back"
chmod 555 "$STATE/config"
run 1 <<<"$ASKED
$NAMED_BACK"
says "docker/demo/state/config"
nothing_swapped
chmod 755 "$STATE/config"
end

begin "the share of the processor isn't a number: refused, nothing done"
echo 'DEMO_PREPARE_CPUS=half' >>"$DEMO/local.env"
run 1 <<<'docker compose version
flock -n 9'
says "DEMO_PREPARE_CPUS"
end

begin "stopped from outside during the pull: the image's name goes back"
touch "$SET/interrupt-pull"
run 1 <<<"${ASKED%$'\n'*}
$NAMED_BACK"
says "stopped from outside"
nothing_swapped
end

begin "git fetch fails: the image's name goes back"
touch "$SET/fail-fetch"
run 1 <<<"$ASKED
git fetch --quiet
$NAMED_BACK"
nothing_swapped
end

begin "the clone can't check the commit out: the image's name goes back"
touch "$SET/fail-checkout-$COMMIT_NEW"
run 1 <<<"$ASKED
git fetch --quiet
git checkout --quiet --detach NEW-COMMIT
$NAMED_BACK"
nothing_swapped
end

begin "the new commit has no update.sh: the clone and the image's name go back"
touch "$SET/no-script-$COMMIT_NEW"
run 1 <<<"$ASKED
git fetch --quiet
git checkout --quiet --detach NEW-COMMIT
$WENT_BACK"
nothing_swapped
end

begin "a new image that passes: every step in order"
echo "$LAST" >"$STATE/previous-image"
echo 33 >"$SET/copies"
run 0 <<<"$ENTERED
$PLAYED
curl DELETE /api/v1/playback/session-1
$SUBTITLES
$PRUNED
docker image inspect LAST-IMAGE
docker image rm LAST-IMAGE"
holds "$STATE/previous-image" "$OLD"
holds "$SET/running" "$NEW"
holds "$DATABASE" "changed by the new server, past 33"
none "$STATE/hold" "$STATE/swapping"
end

begin "the first update, with no share set: no limit, and no image to remove"
echo 'TRUCKBED__SERVER__NAME=TruckBed demo' >"$DEMO/local.env"
run 0 <<<"${ENTERED/held to 1.5/held to 0}
$PLAYED
curl DELETE /api/v1/playback/session-1
$SUBTITLES
$PRUNED"
holds "$STATE/previous-image" "$OLD"
none "$STATE/hold"
end

begin "a film played as it is: one range of it"
touch "$SET/direct"
run 0 <<<"$ENTERED
curl POST /api/v1/items/11/playback
curl GET /api/v1/items/11/stream?fileId=110&session=session-1 bytes 0-65535
curl DELETE /api/v1/playback/session-1
$SUBTITLES
$PRUNED"
none "$STATE/hold"
end

begin "the image before last is the one just replaced: kept"
echo "$OLD" >"$STATE/previous-image"
run 0 <<<"$ENTERED
$PLAYED
curl DELETE /api/v1/playback/session-1
$SUBTITLES
$PRUNED"
holds "$STATE/previous-image" "$OLD"
holds "$SET/commit-$OLD" "$COMMIT_OLD"
end

begin "the library fails: the clone and the image's name go back"
touch "$SET/fail-library"
run 1 <<<"$TAKEN
$WENT_BACK"
nothing_swapped
end

begin "prepare fails: the clone and the image's name go back, not held"
touch "$SET/fail-prepare"
run 1 <<<"$PREPARED
$WENT_BACK"
nothing_swapped
end

begin "prepare fails and the old image doesn't say its commit: the clone stays, the name goes back"
: >"$SET/commit-$OLD"
touch "$SET/fail-prepare"
run 1 <<<"${PREPARED/OLD-IMAGE OLD-COMMIT/OLD-IMAGE -}
${WENT_BACK#*$'\n'}"
nothing_swapped
end

begin "stopped from outside before the swap: the clone and the image's name go back"
touch "$SET/interrupt-prepare"
run 1 <<<"$PREPARED
$WENT_BACK"
says "stopped from outside"
nothing_swapped
end

begin "prepare fails and the name can't go back: said, not held"
touch "$SET/fail-prepare" "$SET/fail-tag"
run 1 <<<"$PREPARED
$WENT_BACK"
says "couldn't be given the name $FAKE_IMAGE"
holds "$SET/running" "$OLD"
none "$STATE/hold"
end

begin "what the list dropped can't be removed: nothing swapped, the clone and the image's name go back"
touch "$SET/fail-library-prune"
run 1 <<<"$FOLLOWED
$WENT_BACK"
says "may be gone" "next run goes on"
nothing_swapped
end

begin "the swap can't be marked: nothing swapped"
mkdir "$STATE/swapping.new"
run 1 <<<"$FOLLOWED
$WENT_BACK"
says "docker/demo/state/swapping" "may be gone" "next run goes on"
nothing_swapped
end

begin "cut off during the visit, and the next run's visit passes: finished without a pull"
echo "$LAST" >"$STATE/previous-image"
echo 33 >"$SET/copies"
echo 'POST /api/v1/auth/demo' >"$SET/cut-at"
run 137 <<<"$STARTED
curl POST /api/v1/auth/demo"
marked
echo "$SCANNING" >"$SET/activity"
run 0 <<<"$RESUMED
docker compose up -d --wait --wait-timeout 300
    the database: changed by the new server, past 33, and a -wal file
${STARTED#"$SWAPPED"$'\n'}
$SCANNED
$PLAYED
curl DELETE /api/v1/playback/session-1
$SUBTITLES
$PRUNED
docker image inspect LAST-IMAGE
docker image rm LAST-IMAGE"
says "cut off"
holds "$STATE/previous-image" "$OLD"
holds "$SET/running" "$NEW"
holds "$DATABASE" "changed by the new server, past 33"
none "$STATE/hold" "$STATE/swapping"
end

begin "cut off during the visit, and the next run's visit fails: the marker's image and database put back"
echo 33 >"$SET/copies"
echo 'POST /api/v1/auth/demo' >"$SET/cut-at"
run 137 <<<"$STARTED
curl POST /api/v1/auth/demo"
marked
an_hour_later
echo 500 >"$SET/status-segment"
run 1 <<<"$RESUMED
docker compose up -d --wait --wait-timeout 300
    the database: changed by the new server, past 33, and a -wal file
${STARTED#"$SWAPPED"$'\n'}
$SHOWN
$PLAYED
$(put_back_with "before the update")"
holds "$DATABASE" "before the update"
none "$DATABASE-wal" "$DATABASE-shm" "$STATE/previous-image"
holds "$SET/running" "$OLD"
held_with "the film's first segment answered 500"
end

begin "cut off while what the list dropped is removed: nothing is marked, and the next run updates from the start"
echo 'build-library.sh docker/demo/state/media --films --offline --prune' >"$SET/cut-at"
run 137 <<<"$FOLLOWED"
none "$STATE/swapping" "$STATE/hold"
holds "$SET/running" "$OLD"
run 0 <<<"update.sh of NEW-COMMIT
$ENTERED
$PLAYED
curl DELETE /api/v1/playback/session-1
$SUBTITLES
$PRUNED"
holds "$SET/running" "$NEW"
holds "$STATE/previous-image" "$OLD"
none "$STATE/hold" "$STATE/swapping"
end

begin "cut off as the new image starts: the next run starts and visits it"
echo 'compose up -d --wait --wait-timeout 300' >"$SET/cut-at"
run 137 <<<"$FOLLOWED
docker compose up -d --wait --wait-timeout 300"
marked
holds "$SET/running" "$OLD"
run 0 <<<"$RESUMED
docker compose up -d --wait --wait-timeout 300
    the database: before the update
${STARTED#"$SWAPPED"$'\n'}
$SHOWN
$PLAYED
curl DELETE /api/v1/playback/session-1
$SUBTITLES
$PRUNED"
holds "$SET/running" "$NEW"
holds "$STATE/previous-image" "$OLD"
none "$STATE/hold" "$STATE/swapping"
end

begin "cut off while putting back: put back from the start, and the new server isn't started on that database"
echo 500 >"$SET/status-segment"
echo 33 >"$SET/copies"
echo "tag $OLD $FAKE_IMAGE" >"$SET/cut-at"
calls="$(put_back_with "")"
run 137 <<<"$ENTERED
$PLAYED
${calls%%docker compose up*}"
# The power went while the copy was being written.
echo "half of the copy" >"$DATABASE"
run 1 <<<"${RESUMED/NEW-COMMIT/OLD-COMMIT}
$(put_back_with "before the update" | tail -n +2)"
holds "$DATABASE" "before the update"
holds "$DATABASE.schema-33" "before the update"
holds "$SET/running" "$OLD"
holds "$STATE/update-failed.log" "the log of $NEW"$'\n'"and what it says on the other stream"
held_with "the film's first segment answered 500"
end

begin "cut off, and Docker doesn't answer the next run: left to the one after it"
echo 'POST /api/v1/auth/demo' >"$SET/cut-at"
run 137 <<<"$STARTED
curl POST /api/v1/auth/demo"
touch "$SET/fail-ps"
run 1 <<<"${RESUMED%%$'\n'docker compose --profile*}"
marked
holds "$SET/running" "$NEW"
none "$STATE/hold"
end

for marker in "is empty" "names no image" "can't be read"; do
    begin "cut off, and the marker $marker: held, nothing put back"
    echo "$NEW" >"$SET/running"
    case "$marker" in
        *empty) : >"$STATE/swapping" ;;
        names*) echo "sha256:12 $COMMIT_OLD 1" >"$STATE/swapping" ;;
        *) echo "$OLD $COMMIT_OLD 1" >"$STATE/swapping"; chmod 000 "$STATE/swapping" ;;
    esac
    run 1 <<<'docker compose version
flock -n 9'
    holds "$SET/running" "$NEW"
    holds "$DATABASE" "before the update"
    for text in "The demo needs a look" docker/demo/state/swapping "$(date +%Y-)" "$REBUILD"; do
        grep -qsF -- "$text" "$STATE/hold" || wrong+=("docker/demo/state/hold doesn't say \"$text\"")
    done
    none "$STATE/swapping"
    end
done

begin "a segment fails after the database changed: image and database put back"
echo 500 >"$SET/status-segment"
echo 33 >"$SET/copies"
echo "the log of last week's failure" >"$STATE/update-failed.log"
chmod 644 "$STATE/update-failed.log"
file="$(stat -c '%i %a' "$DATABASE")"
run 1 <<<"$ENTERED
$PLAYED
$(put_back_with "before the update")"
holds "$DATABASE" "before the update"
[ "$(stat -c '%i %a' "$DATABASE")" = "$file" ] || wrong+=("the database isn't the same file with the same mode")
holds "$DATABASE.schema-33" "before the update"
none "$DATABASE-wal" "$DATABASE-shm" "$STATE/previous-image"
holds "$STATE/update-failed.log" "the log of $NEW"$'\n'"and what it says on the other stream"
[ "$(stat -c %a "$STATE/update-failed.log")" = 600 ] || wrong+=("others than its owner can read the failed server's log")
holds "$SET/running" "$OLD"
held_with "the film's first segment answered 500"
end

begin "the failed server's log can't be read: said, and putting back goes on"
echo 500 >"$SET/status-segment"
touch "$SET/fail-logs"
run 1 <<<"$ENTERED
$PLAYED
$(put_back_with "before the update, and a -wal file")"
says "the failed server's log couldn't be kept"
holds "$SET/running" "$OLD"
held_with "the failed server's log couldn't be kept"
end

begin "a segment fails and the database has no newer copy: left as it is"
echo 500 >"$SET/status-segment"
run 1 <<<"$ENTERED
$PLAYED
$(put_back_with "before the update, and a -wal file")"
holds "$DATABASE" "before the update"
holds "$DATABASE-wal" wal
holds "$DATABASE-shm" shm
holds "$SET/running" "$OLD"
held_with "the film's first segment answered 500"
end

begin "the change to the database stopped halfway: the first copy goes back, not the newest"
touch "$SET/fail-up"
echo 33 34 >"$SET/copies"
run 1 <<<"$SWAPPED
$(put_back_with "before the update")"
holds "$DATABASE" "before the update"
none "$DATABASE-wal" "$DATABASE-shm"
held_with "healthy"
end

begin "the new server never gets healthy: put back"
touch "$SET/fail-up"
echo 33 >"$SET/copies"
run 1 <<<"$SWAPPED
$(put_back_with "before the update")"
holds "$DATABASE" "before the update"
none "$DATABASE-wal" "$DATABASE-shm"
holds "$SET/running" "$OLD"
held_with "healthy"
end

begin "the server that runs isn't the new image: put back"
touch "$SET/no-swap"
run 1 <<<"${STARTED%NEW-IMAGE}OLD-IMAGE
$(put_back_with "before the update, and a -wal file")"
held_with "isn't the new image"
end

begin "a segment has no bytes: put back"
touch "$SET/no-bytes"
run 1 <<<"$ENTERED
$PLAYED
$(put_back_with "before the update, and a -wal file")"
held_with "no bytes"
end

begin "a segment doesn't arrive in time: put back"
touch "$SET/stalls"
run 1 <<<"$ENTERED
$PLAYED
$(put_back_with "before the update, and a -wal file")"
held_with "didn't arrive"
end

begin "a subtitle track fails: put back"
echo 422 >"$SET/status-subtitle"
run 1 <<<"$ENTERED
$PLAYED
curl DELETE /api/v1/playback/session-1
${SUBTITLES%%s2.vtt*}s2.vtt
$(put_back_with "before the update, and a -wal file")"
held_with "422"
end

begin "a visitor is shown no title: put back"
echo '[]' >"$SET/libraries"
run 1 <<<"$STARTED
curl POST /api/v1/auth/demo
curl GET /api/v1/libraries/activity
curl GET /api/v1/libraries
$(put_back_with "before the update, and a -wal file")"
held_with "no title"
end

begin "the server still scans its libraries at first: waited, and the titles are listed once it is done"
echo "$SCANNING" >"$SET/activity"
run 0 <<<"$STARTED
$SCANNED
$PLAYED
curl DELETE /api/v1/playback/session-1
$SUBTITLES
$PRUNED"
holds "$SET/running" "$NEW"
none "$STATE/hold"
end

begin "the scan never ends: the visit fails at its limit, put back"
echo '{"running":{"libraryId":1,"phase":"scanning","done":0,"total":1},"queued":[],"index":{"state":"done"}}' >"$SET/activity"
echo 33 >"$SET/copies"
tries=''
for _ in {1..120}; do tries+=$'curl GET /api/v1/libraries/activity\nsleep 5\n'; done
run 1 <<<"$STARTED
curl POST /api/v1/auth/demo
${tries}curl GET /api/v1/libraries/activity
$(put_back_with "before the update")"
holds "$DATABASE" "before the update"
holds "$SET/running" "$OLD"
held_with "still scanning after 600 s"
end

begin "a visitor can't read whether the server scans: put back"
echo 403 >"$SET/status-activity"
run 1 <<<"$STARTED
curl POST /api/v1/auth/demo
curl GET /api/v1/libraries/activity
$(put_back_with "before the update, and a -wal file")"
held_with "answered 403"
end

begin "the answer doesn't say whether the server scans: put back"
echo '{"index":{"state":"done"}}' >"$SET/activity"
run 1 <<<"$STARTED
curl POST /api/v1/auth/demo
curl GET /api/v1/libraries/activity
$(put_back_with "before the update, and a -wal file")"
held_with "something else than the API describes"
end

begin "stopped from outside during the visit: put back"
touch "$SET/interrupt"
echo 33 >"$SET/copies"
run 1 <<<"$ENTERED
$PLAYED
$(put_back_with "before the update")"
holds "$DATABASE" "before the update"
held_with "stopped from outside"
end

begin "nobody reads its output any more: it goes on, and puts back"
echo 500 >"$SET/status-segment"
echo 33 >"$SET/copies"
READER='head -n 1' run 1 <<<"$ENTERED
$PLAYED
$(put_back_with "before the update")"
holds "$DATABASE" "before the update"
holds "$SET/running" "$OLD"
held_with "the film's first segment answered 500"
end

begin "the old image doesn't say its commit: put back, the clone stays"
: >"$SET/commit-$OLD"
echo 500 >"$SET/status-segment"
calls="$ENTERED
$PLAYED
$(put_back_with "before the update, and a -wal file")"
calls="${calls/OLD-IMAGE OLD-COMMIT/OLD-IMAGE -}"
run 1 <<<"${calls/git checkout --quiet --detach OLD-COMMIT$'\n'/}"
holds "$SET/running" "$OLD"
held_with "500"
end

begin "the new server doesn't stop: the database isn't touched, the rest goes on"
echo 500 >"$SET/status-segment"
echo 33 >"$SET/copies"
touch "$SET/fail-stop"
calls="$(put_back_with "changed by the new server, past 33, and a -wal file")"
calls=${calls/stop truckbed/stop truckbed$'\n'docker compose ps --quiet truckbed}
run 1 <<<"$ENTERED
$PLAYED
$calls"
holds "$DATABASE" "changed by the new server, past 33"
holds "$DATABASE-wal" wal
held_with "truckbed.db.schema-33" "may still be running"
end

begin "every step of putting back fails: the next is still tried, and the hold says so"
echo 500 >"$SET/status-segment"
touch "$SET/fail-checkout-$COMMIT_OLD" "$SET/fail-tag" "$SET/fail-up-again" "$SET/fail-up"
# No file can be written there, so Docker isn't asked for the log either.
mkdir "$STATE/update-failed.log"
run 1 <<<"$SWAPPED
$(put_back_with "before the update, and a -wal file" NEW-IMAGE | tail -n +2)"
held_with "healthy" "log couldn't be kept" "check" "the name" "isn't the image before"
end

begin "always busy (remote_rate_limit): waited, then passed without a playback"
echo 1000 >"$SET/busy-playback"
echo remote_rate_limit >"$SET/busy-code"
tries=''
for _ in {1..10}; do tries+=$'curl POST /api/v1/items/11/playback\nsleep 30\n'; done
run 0 <<<"$ENTERED
${tries}curl POST /api/v1/items/11/playback
$SUBTITLES
$PRUNED"
holds "$SET/running" "$NEW"
holds "$STATE/previous-image" "$OLD"
none "$STATE/hold"
says "wasn't tried"
end

begin "busy for a while: played once there is a place"
echo 2 >"$SET/busy-playback"
echo remote_rate_limit >"$SET/busy-code"
run 0 <<<"$ENTERED
curl POST /api/v1/items/11/playback
sleep 30
curl POST /api/v1/items/11/playback
sleep 30
$PLAYED
curl DELETE /api/v1/playback/session-1
$SUBTITLES
$PRUNED"
none "$STATE/hold"
end

begin "always full (demo_full): waited, then passed without a visitor"
echo 1000 >"$SET/busy-enter"
echo demo_full >"$SET/busy-code"
tries=''
for _ in {1..5}; do tries+=$'curl POST /api/v1/auth/demo\nsleep 60\n'; done
run 0 <<<"$STARTED
${tries}curl POST /api/v1/auth/demo
$PRUNED"
none "$STATE/hold"
says "wasn't tried"
end

begin "too many entries from one address (429 too_many_requests): waited, then passed without a visitor"
echo 1000 >"$SET/busy-enter"
echo 429 >"$SET/busy-status"
echo too_many_requests >"$SET/busy-code"
run 0 <<<"$STARTED
${tries}curl POST /api/v1/auth/demo
$PRUNED"
holds "$SET/running" "$NEW"
none "$STATE/hold"
says "wasn't tried"
end

begin "a 429 with another code isn't busy: put back"
echo 1000 >"$SET/busy-playback"
echo 429 >"$SET/busy-status"
echo remote_stream_limit >"$SET/busy-code"
run 1 <<<"$ENTERED
curl POST /api/v1/items/11/playback
$(put_back_with "before the update, and a -wal file")"
held_with "429 (remote_stream_limit)"
end

begin "a 503 with another code isn't busy: put back"
echo 1000 >"$SET/busy-playback"
echo unavailable >"$SET/busy-code"
run 1 <<<"$ENTERED
curl POST /api/v1/items/11/playback
$(put_back_with "before the update, and a -wal file")"
held_with "503"
end

begin "prune fails: said, not held, and the replaced image is remembered"
echo "$LAST" >"$STATE/previous-image"
touch "$SET/fail-prune"
run 1 <<<"$ENTERED
$PLAYED
curl DELETE /api/v1/playback/session-1
$SUBTITLES
$PRUNED
docker image inspect LAST-IMAGE
docker image rm LAST-IMAGE"
holds "$STATE/previous-image" "$OLD"
holds "$SET/running" "$NEW"
none "$STATE/hold"
end

[ -z "$name" ] || { echo "test-update: the case \"$name\" didn't end" >&2; exit 1; }
if [ "$failed" -gt 0 ]; then
    echo "test-update: $failed of $begun cases failed" >&2
    exit 1
fi
echo "test-update: $begun cases passed"
