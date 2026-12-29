#!/usr/bin/env bash
# Updates the demo server of compose.yaml to the image CI published last, and puts the image before
# back when the new one fails.
#
#   docker/demo/update.sh
#
# The nightly timer runs it (compose.yaml, "Updating"), and by hand it does the same at once. Why it
# works this way is in docs/decisions.md, "The demo follows `main`". In order:
#
#   1. Nothing happens while docker/demo/state/hold is there, or while another run is at work.
#   2. Pull the image. When it is the one the server runs from, that was all.
#   3. Check the image's commit out in this clone and go on with that commit's update.sh.
#   4. Add to the library what the new list (dev/demo/sources.tsv) names, make the qualities the new image
#      asks for, with that image, and remove from the library what the list doesn't name. The old server
#      keeps serving, and lists a removed film until step 5: that is why the removal comes last. A failure
#      up to here checks its commit out again, gives its image the name in compose.yaml again and ends.
#      Films may be gone from the folder by then, and the next run goes on.
#   5. Start the new image and visit it: enter, wait until the server has scanned its libraries, as it does
#      when it starts, play the first film, fetch every subtitle track.
#      docker/demo/state/swapping is there until this step or the next is done. A run that finds it
#      pulls nothing: it finishes the update that a power cut or kill -9 ended there.
#   6. After a failure in step 5, keep the failed server's log in docker/demo/state/update-failed.log,
#      put back the database, the commit and the image, and write docker/demo/state/hold. The library stays
#      as the new list has it: hold says how to bring the other films back.
#   7. After a visit that passed, remove the qualities nothing asks for any more and the image before
#      last. The one just replaced stays; docker/demo/state/previous-image names it.
#
# It ends with status 0 when the demo is up to date, held, or being updated by another run, and with
# 1 when something failed. Needs docker with the compose plugin, git, curl, jq and flock, a user who
# may use Docker, and that user's id as PUID in compose.yaml: the database is the server's own file.
set -euo pipefail
export LC_ALL=C

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
STATE="$HERE/state"
DB="$STATE/config/truckbed.db"
SERVICE=truckbed

# Seconds. A Docker call that hangs ends after the first, so that the step after it is still tried.
DOCKER_LIMIT=600
HEALTHY_LIMIT=300
# A film's bytes share the total rate for remote streams with everyone who came back after the swap.
MEDIA_LIMIT=180
# How long the visit waits for a place on a busy server, in all.
BUSY_LIMIT=300
# How long it waits for the end of the scan a server starts with, and between two looks at it. The demo's
# library takes seconds. A limit that is too short puts a good image back, and holds updates.
SCAN_LIMIT=600
SCAN_PAUSE=5

# What on_exit has to undo: nothing (idle), the image's new name (pulled), that and the checkout
# (checked-out) or the swap (swapped).
PHASE=idle
DOING='starting' REASON='' WORK=''
IMAGE='' PORT='' PREPARE='' ID='' COMMIT=''
OLD_IMAGE='' OLD_COMMIT='' NEW_IMAGE='' NEW_COMMIT='' STARTED=''
# Why the image before was being put back when that was cut off. Empty: it wasn't.
AGAIN=''

# Without a reader (a closed pipe or terminal) the run goes on in silence: stopping there could leave
# the swap half done.
say() { echo "update: $*" 2>/dev/null || exec >/dev/null 2>&1; }
step() { DOING="$*"; say "$*"; }
# Ends the run. on_exit undoes what has to be undone.
fail() {
    REASON="$*"
    say "failed: $REASON" >&2
    exit 1
}

# ---- Docker and git ---------------------------------------------------------------------------

soon() { timeout --foreground --kill-after=30 "$DOCKER_LIMIT" "$@" </dev/null; }
compose() { soon docker compose -f "$HERE/compose.yaml" "$@"; }
# The one-off container that makes the qualities. Hours are fine, so it has no limit of its own.
prepare() { docker compose -f "$HERE/compose.yaml" --profile prepare run --rm -T prepare "$@" </dev/null; }

# Reads the image's name, the server's port and the command of `prepare` from the compose file.
read_compose() {
    local config
    config="$(compose --profile prepare config --format json)" \
        && IMAGE="$(jq -er ".services.$SERVICE.image" <<<"$config")" \
        && PORT="$(jq -er ".services.$SERVICE.ports[0].published" <<<"$config")" \
        && PREPARE="$(jq -er '.services.prepare.command[]' <<<"$config")"
}

# Reads an image's id, and the commit its label names (empty without one).
read_image() { # read_image <name or id>
    local facts
    facts="$(soon docker image inspect "$1")" \
        && ID="$(jq -er '.[0].Id' <<<"$facts")" \
        && COMMIT="$(jq -r '.[0].Config.Labels["org.opencontainers.image.revision"] // ""' <<<"$facts")" \
        || return 1
    [[ "$COMMIT" =~ ^[0-9a-f]{40}$ ]] || COMMIT=''
}

# Prints the id of the image the server runs from, or nothing when no server runs. It is the id the
# image gives itself, as everywhere in this script: how a container names its image depends on Docker's
# image store.
running_image() {
    local container image
    container="$(compose ps --quiet "$SERVICE")" || return 1
    [ -n "$container" ] || return 0
    image="$(soon docker inspect --format '{{.Image}}' "$container")" && read_image "$image" || return 1
    echo "$ID"
}

# Without the lock's descriptor: git can leave a cleanup running, which would hold the lock.
checkout() { git checkout --quiet --detach "$1" 9>&-; }

# Gives the image before the name the compose file uses again: whatever starts the demo starts that one.
name_back() {
    say "giving $OLD_IMAGE the name $IMAGE again"
    soon docker tag "$OLD_IMAGE" "$IMAGE"
}

# ---- before anything ----------------------------------------------------------------------------

need_tools() {
    local tool missing=''
    for tool in docker git curl jq flock; do
        command -v "$tool" >/dev/null 2>&1 || missing+=" $tool"
    done
    [ -z "$missing" ] || fail "not installed:$missing"
    docker compose version >/dev/null 2>&1 || fail "docker has no compose plugin"
}

not_started() { fail "the demo isn't started. The first-start steps are at the top of docker/demo/compose.yaml"; }

# One run at a time. The lock is on descriptor 9, which the next commit's update.sh inherits.
take_lock() {
    { : >&9; } 2>/dev/null || exec 9>>"$STATE/update.lock"
    flock -n 9 && return
    [ "$?" = 1 ] || fail "docker/demo/state/update.lock can't be locked"
    PHASE=idle
    say "another update is running, so this one has nothing to do"
    exit 0
}

# DEMO_PREPARE_CPUS from local.env, for compose.yaml, which holds `prepare` to it. 0 is no limit.
read_share() {
    local share=''
    [ ! -f "$HERE/local.env" ] || share="$(sed -n 's/^[[:space:]]*DEMO_PREPARE_CPUS=\([^#]*\).*/\1/p' "$HERE/local.env" | tail -n 1)"
    share="${share//[[:space:]\"\']/}"
    [[ "${share:=0}" =~ ^[0-9]+([.][0-9]+)?$ ]] \
        || fail "DEMO_PREPARE_CPUS in docker/demo/local.env has to be a number of processors, such as 1.5"
    export DEMO_PREPARE_CPUS="$share"
}

# Whether this user could put the database back. The server makes its copy readable to its own user
# alone, so nobody else can, and then the new image had better not touch the database at all.
can_put_back() {
    [ -w "$STATE/config" ] && [ -x "$STATE/config" ] && { [ -O "$DB" ] || [ "$EUID" = 0 ]; }
}

# ---- the update, up to the checkout -------------------------------------------------------------

look_for_update() {
    STARTED="$(date +%s)"
    OLD_IMAGE="$(running_image)" || fail "Docker didn't say whether the demo runs, and from which image. Its first-start steps are at the top of docker/demo/compose.yaml"
    [ -n "$OLD_IMAGE" ] || not_started
    read_image "$OLD_IMAGE" || fail "the image the server runs from can't be inspected"
    OLD_COMMIT="$COMMIT"
    read_compose || fail "docker/demo/compose.yaml can't be read"

    step "pulling $IMAGE"
    # Set before the pull: a signal is only heard once it has ended, and the name has moved by then.
    PHASE=pulled
    docker pull --quiet "$IMAGE" </dev/null || { PHASE=idle; fail "the image couldn't be pulled"; }
    read_image "$IMAGE" || fail "the pulled image can't be inspected"
    if [ "$ID" = "$OLD_IMAGE" ]; then
        PHASE=idle
        say "nothing new: the server runs from this image"
        exit 0
    fi
    [ -n "$COMMIT" ] || fail "the new image doesn't say which commit it was built from (org.opencontainers.image.revision)"
    can_put_back || fail "docker/demo/state/config and its truckbed.db have to belong to the user who runs this (id $EUID). Otherwise a failed update couldn't put the database back"

    step "checking out $COMMIT, the new image's commit"
    git fetch --quiet 9>&- || fail "git fetch failed"
    checkout "$COMMIT" || fail "this clone can't check the commit out"
    PHASE=checked-out
    # A failed exec would end this script without its traps.
    [ -x "$HERE/update.sh" ] || fail "the new image's commit has no docker/demo/update.sh to go on with"
    # The arguments are read by the update.sh of another commit: keep them as they are.
    exec "$HERE/update.sh" --after-checkout "$OLD_IMAGE" "${OLD_COMMIT:--}" "$STARTED"
}

# ---- the update, from the new commit's script ---------------------------------------------------

update() {
    read_compose || fail "docker/demo/compose.yaml can't be read"
    read_image "$IMAGE" || fail "$IMAGE can't be inspected"
    NEW_IMAGE="$ID" NEW_COMMIT="$COMMIT"
    # Made here, so that a full disk shows before the swap.
    WORK="$(mktemp -d)" || fail "there is no room for temporary files"
    local gone="Films the new list doesn't name may be gone from docker/demo/state/media already, and the next run goes on from there"

    step "bringing the library up to date"
    dev/demo/build-library.sh docker/demo/state/media --films || fail "the library couldn't be brought up to date"

    step "making the qualities the new image asks for"
    prepare || fail "not every quality could be made"

    # Nothing slow after this and before the swap: until then the old server lists what is gone.
    step "removing from the library what the new list doesn't name"
    dev/demo/build-library.sh docker/demo/state/media --films --offline --prune \
        || fail "what the new list doesn't name couldn't be removed from the library. $gone"

    step "starting the new image"
    mark_swap || fail "docker/demo/state/swapping couldn't be written, so a cut-off swap would go unnoticed. $gone"
    PHASE=swapped
    prove
}

# Starts the new image and visits it. From the swap on, a failure puts the image before back.
prove() {
    compose up -d --wait --wait-timeout "$HEALTHY_LIMIT" || fail "the new server didn't get healthy"
    [ "$(running_image)" = "$NEW_IMAGE" ] || fail "the server that runs isn't the new image"

    step "visiting the new server"
    visit
    PHASE=idle
    unmark_swap || say "failed: docker/demo/state/swapping couldn't be removed, so the next run visits again" >&2
    say "the visit passed: the demo runs from $NEW_IMAGE (commit ${NEW_COMMIT:-unknown})"

    clean_up
}

# ---- a swap that was cut off --------------------------------------------------------------------

# Writes docker/demo/state/swapping, which is there from the swap until the visit has passed or the image
# before is back. A power cut or kill -9 in between leaves it, and the next run finishes that update.
# The first line is what --after-checkout carries, for the update.sh of any commit: keep it as it is. The
# second is there once the image before is being put back, and says why. The file is on the disk, whole,
# before what it stands for begins.
mark_swap() { # mark_swap [<why the image before is put back>]
    local new="$STATE/swapping.new"
    printf '%s\n' "$OLD_IMAGE ${OLD_COMMIT:--} $STARTED" "$@" >"$new" \
        && sync -- "$new" && mv -f -- "$new" "$STATE/swapping" && sync -- "$STATE"
}
unmark_swap() { rm -f -- "$STATE/swapping" "$STATE/swapping.new"; }

# Finishes an update that was cut off. No live run owns the marker: this one has the lock.
finish_swap() {
    local lines=() words=()
    step "an update was cut off after its swap: finishing it"
    mapfile -t lines <"$STATE/swapping" && read -r -a words <<<"${lines[0]:-}" && carried "${words[@]}" \
        || give_up_swap "${lines[*]}"
    AGAIN="${lines[1]:-}"

    # A failure before the phase changes puts nothing back and leaves the marker: with a full disk, or a
    # Docker that isn't up, the next run tries again.
    WORK="$(mktemp -d)" || fail "there is no room for temporary files"
    compose ps --quiet "$SERVICE" >/dev/null || fail "Docker doesn't answer, so the next run finishes the update"
    PHASE=swapped
    read_compose || fail "docker/demo/compose.yaml can't be read"
    read_image "$IMAGE" || fail "$IMAGE can't be inspected"
    # The name can be the image before's again already, when putting back was cut off.
    [ "$ID" = "$OLD_IMAGE" ] || NEW_IMAGE="$ID" NEW_COMMIT="$COMMIT"
    # Putting back that was cut off starts over. The database may be half written, and the new server isn't
    # started on it: it would copy that over the copy the image before needs.
    [ -z "$AGAIN" ] || fail "$AGAIN"
    prove
}

# The marker doesn't say what ran before the swap, so nothing can be put back.
give_up_swap() { # give_up_swap <what the marker holds>
    REASON="an update was cut off after its swap, and docker/demo/state/swapping doesn't say what ran before"
    {
        echo "What failed: $REASON."
        echo "It held: ${1:-nothing that can be read}"
        echo "Nothing was put back, and nobody visited the server that runs. The demo needs a look."
    } | write_hold && unmark_swap
    fail "$REASON"
}

# Runs after the update is done, so a failure here ends with status 1 and puts nothing back.
clean_up() {
    local command before='' status=0
    step "removing the qualities nothing asks for any more"
    mapfile -t command <<<"$PREPARE"
    prepare "${command[@]}" --prune || { say "failed: the old qualities couldn't be removed" >&2; status=1; }

    [ ! -e "$STATE/previous-image" ] || before="$(cat "$STATE/previous-image")" || status=1
    echo "$OLD_IMAGE" >"$STATE/previous-image" || { say "failed: docker/demo/state/previous-image couldn't be written" >&2; status=1; }
    # After a step back by hand, the image before last can be the one just replaced, or the new one.
    if [ -n "$before" ] && [ "$before" != "$OLD_IMAGE" ] && [ "$before" != "$NEW_IMAGE" ]; then
        step "removing the image before last"
        if ! soon docker image inspect "$before" >/dev/null 2>&1; then
            say "it is gone already"
        else
            soon docker image rm "$before" || { say "failed: $before couldn't be removed" >&2; status=1; }
        fi
    fi
    [ "$status" != 0 ] || say "done"
    exit "$status"
}

# ---- the visit ----------------------------------------------------------------------------------

TOKEN='' WHAT='' STATUS='' ANSWER='' WAITED=0 TITLES=()

# Sends one request. Its status goes to STATUS, its body and headers to files in WORK.
ask() { # ask <what, for the log> <seconds> <method> <address> [curl arguments]
    local seconds="$2" method="$3" address="$4" signed=()
    WHAT="$1"
    shift 4
    [ -z "$TOKEN" ] || signed=(--header "Authorization: Bearer $TOKEN")
    : >"$WORK/body"
    STATUS="$(curl --silent --show-error --noproxy '*' --connect-timeout 10 --max-time "$seconds" --request "$method" \
        --dump-header "$WORK/headers" --output "$WORK/body" --write-out '%{http_code}' \
        "${signed[@]}" "$@" -- "http://127.0.0.1:$PORT$address")" \
        || fail "$WHAT didn't arrive whole within $seconds s"
}

# The visit fails unless the last answer has this status, and bytes.
expect() { # expect <status>
    local code
    if [ "$STATUS" != "$1" ]; then
        code="$(code_of)"
        fail "$WHAT answered $STATUS${code:+ ($code)}, not $1"
    fi
    [ "$1" = 204 ] || [ -s "$WORK/body" ] || fail "$WHAT answered $STATUS with no bytes"
}
code_of() { jq -r '.code? // empty' "$WORK/body" 2>/dev/null || true; }

# Reads from the last answer into ANSWER.
read_answer() { # read_answer <jq filter>
    ANSWER="$(jq -r "$1" "$WORK/body")" || fail "$WHAT answered something else than the API describes"
}

# Asks for something the server has a limited number of places for. A server with none left, or with too
# many entries from this address, answers as it is built to: wait as long as it says and ask again.
# Returns 1 when it is still busy at the limit.
ask_for_a_place() { # as ask
    local code after
    while true; do
        ask "$@"
        code="$(code_of)"
        case "$STATUS $code" in
            '503 demo_full' | '503 remote_rate_limit' | '429 too_many_requests') ;;
            *) return 0 ;;
        esac
        after="$(sed -n 's/^retry-after:[[:space:]]*\([0-9]\{1,4\}\)[[:space:]]*$/\1/Ip' "$WORK/headers" | tail -n 1)"
        [ "${after:=30}" -gt 0 ] || after=1
        [ $((WAITED + after)) -le "$BUSY_LIMIT" ] || return 1
        say "the server is busy ($code): asking again in $after s"
        sleep "$after"
        WAITED=$((WAITED + after))
    done
}

visit() {
    if ! ask_for_a_place "entering as a visitor" 30 POST /api/v1/auth/demo \
        --header 'Content-Type: application/json' --data '{"client":"demo-update","deviceName":"Update check"}'; then
        say "still busy: the server answers as it should, and a playback wasn't tried"
        return 0
    fi
    expect 200
    # A bearer token: the demo's cookie is for HTTPS only.
    read_answer '.token // error("no token")'
    TOKEN="$ANSWER"
    wait_for_scan
    find_titles
    [ "${#TITLES[@]}" -gt 0 ] || fail "a visitor is shown no title that can be played"
    play_first
    fetch_subtitles
}

# Waits for the scan the server starts with (docker/demo/demo.env). Until it is done, the server's lists
# can hold a film that is gone and lack one that is new.
wait_for_scan() {
    local waited=0
    while true; do
        ask "whether the server scans its libraries" 30 GET /api/v1/libraries/activity
        expect 200
        read_answer 'if has("running") and (.queued | type) == "array" then .running == null and .queued == [] else error("no scans") end'
        [ "$ANSWER" != true ] || return 0
        [ $((waited + SCAN_PAUSE)) -le "$SCAN_LIMIT" ] || fail "the server was still scanning after $waited s"
        [ "$waited" != 0 ] || say "the server scans its libraries: waiting until it is done"
        sleep "$SCAN_PAUSE"
        waited=$((waited + SCAN_PAUSE))
    done
}

# Puts the ids of the titles that can be played into TITLES, in the order a visitor is shown them.
find_titles() {
    local library offset total count
    ask "the list of libraries" 30 GET /api/v1/libraries
    expect 200
    read_answer '.[].id'
    for library in $ANSWER; do
        offset=0 total=1
        while [ "$offset" -lt "$total" ]; do
            ask "a library's titles" 30 GET "/api/v1/libraries/$library/items?limit=500&offset=$offset"
            expect 200
            read_answer '"\(.total) \(.items | length)"'
            read -r total count <<<"$ANSWER"
            [ "$count" -gt 0 ] || break
            offset=$((offset + count))
            read_answer '.items[] | "\(.kind) \(.id)"'
            add_titles "$ANSWER"
        done
    done
}
add_titles() { # add_titles <lines of kind and id>
    local kind id
    while read -r kind id; do
        case "$kind" in
            movie | episode) TITLES+=("$id") ;;
            series | season)
                ask "a series' episodes" 30 GET "/api/v1/items/$id/children"
                expect 200
                read_answer '.[] | "\(.kind) \(.id)"'
                add_titles "$ANSWER"
                ;;
        esac
    done <<<"$1"
}

# Plays the start of the first film as the web player in Chromium does, and ends the playback: it
# would keep its place in the total rate for remote streams.
play_first() {
    local request mode session address variant init segment
    request="$(jq -ec '{capabilities: (.capabilities[] | select(.name == "chromium") | .capabilities), preferredMaxHeight: 1080}' \
        crates/server/src/prepare-shapes.json)" || fail "crates/server/src/prepare-shapes.json has no entry for Chromium"
    say "playing title ${TITLES[0]}"
    if ! ask_for_a_place "the first film's playback" 60 POST "/api/v1/items/${TITLES[0]}/playback" \
        --header 'Content-Type: application/json' --data "$request"; then
        say "still busy: the server answers as it should, and a playback wasn't tried"
        return 0
    fi
    expect 200
    read_answer '"\(.mode) \(.sessionId // error("no session")) \(.url // error("no address"))"'
    read -r mode session address <<<"$ANSWER"
    if [ "$mode" = direct ]; then
        ask "the film's file" "$MEDIA_LIMIT" GET "$address" --range 0-65535
        expect 206
    else
        ask "the film's playlist" "$MEDIA_LIMIT" GET "$address"
        expect 200
        variant="$(address_in "$address" "$(first_entry)")"
        ask "the playlist of the film's first variant" "$MEDIA_LIMIT" GET "$variant"
        expect 200
        init="$(sed -n '/^#EXT-X-MAP:/{s/.*URI="\([^"]*\)".*/\1/p;q;}' "$WORK/body")"
        segment="$(first_entry)"
        [ -n "$init" ] && [ -n "$segment" ] || fail "$WHAT names no init piece or no segment"
        ask "the film's init piece" "$MEDIA_LIMIT" GET "$(address_in "$variant" "$init")"
        expect 200
        ask "the film's first segment" "$MEDIA_LIMIT" GET "$(address_in "$variant" "$segment")"
        expect 200
    fi
    ask "ending the playback" 30 DELETE "/api/v1/playback/$session"
    expect 204
}
# The first address a playlist lists.
first_entry() { sed -n '/^[^#[:space:]]/{p;q;}' "$WORK/body"; }
# What an address in a playlist means.
address_in() { # address_in <the playlist's address> <an address in it>
    local playlist="${1%%\?*}"
    case "$2" in
        /*) echo "$2" ;;
        *) echo "${playlist%/*}/$2" ;;
    esac
}

# Every subtitle track of every title, which also leaves them converted in the server's cache.
fetch_subtitles() {
    local title track
    say "fetching the subtitle tracks of ${#TITLES[@]} titles"
    for title in "${TITLES[@]}"; do
        ask "a title" 30 GET "/api/v1/items/$title"
        expect 200
        read_answer '.files[] | "\(.id)/subtitles/" as $track
            | (.streams[] | select(.kind == "subtitle") | "\($track)s\(.index).vtt"), (.externalSubtitles[] | "\($track)x\(.id).vtt")'
        for track in $ANSWER; do
            # The server gives a conversion 300 s.
            ask "subtitle track $track of title $title" 330 GET "/api/v1/items/$title/files/$track"
            # A track of images has no text: that answer is the right one.
            [ "$STATUS" = 422 ] && [ "$(code_of)" = image_subtitle ] || expect 200
        done
    done
}

# ---- when it fails ------------------------------------------------------------------------------

# Ends a run that pulled a new image and didn't swap. The old server never stopped: its commit and its
# image's name go back, or a start by hand would take an image nobody visited. The next pull names the
# new image again.
undo_pull() {
    say "nothing was swapped: the server goes on as it is"
    if [ "$PHASE" = checked-out ]; then
        # First: a marker without a swap would have the next run swap.
        unmark_swap
        if [ -n "$OLD_COMMIT" ]; then
            say "checking out $OLD_COMMIT, the running server's commit"
            checkout "$OLD_COMMIT" || say "failed: the clone couldn't check it out" >&2
        else
            say "the running server's image doesn't say its commit, so the clone stays where it is"
        fi
        read_compose || say "failed: docker/demo/compose.yaml can't be read" >&2
    fi
    name_back || say "failed: $OLD_IMAGE couldn't be given the name $IMAGE. Until the next pull, that name is an image's nobody visited" >&2
}

# Prints the copy of the database the old image needs, or nothing when the new server made none. The
# server copies the database before it changes it, to a name with the number of its layout. When the
# change stops halfway, the server starts again and copies what is then half changed, under a higher
# number. So of the copies made since the run began, the one with the lowest number is the old image's.
copy_to_put_back() {
    local file number changed lowest='' found=''
    for file in "$DB".schema-*; do
        number="${file##*.schema-}"
        # Also passes over a copy that wasn't finished (`.tmp`).
        [[ "$number" =~ ^[0-9]+$ ]] || continue
        changed="$(stat -c %Y -- "$file")" || return 1
        [ "$changed" -gt "$STARTED" ] || continue
        if [ -z "$lowest" ] || [ "$number" -lt "$lowest" ]; then
            lowest="$number" found="$file"
        fi
    done
    echo "$found"
}

# Keeps the failed server's log: it is gone once the image before gets a container in its place. Only
# this user may read the file, since a server's log holds addresses.
keep_log() {
    local file="$STATE/update-failed.log"
    # Putting back that starts over: the container may be the image before's by now, and the log is kept.
    if [ -n "$AGAIN" ]; then
        [ -f "$file" ]
        return
    fi
    rm -f -- "$file"
    (umask 077 && compose logs --no-color --tail 5000 "$SERVICE" >"$file" 2>&1)
}

# Writes docker/demo/state/hold, which stops every later run, with the lines on stdin in it. Nothing here
# fetches the films an update removed: a run that puts things back doesn't depend on other hosts.
write_hold() {
    {
        echo "Updates of the demo are held since $(date '+%Y-%m-%d %H:%M:%S %z')."
        cat
        echo "The library folder may hold only the new list's films: dev/demo/build-library.sh docker/demo/state/media --films, run at the commit checked out now, brings back the films of that commit's list, and a scan from the dashboard shows them again."
        echo "docker/demo/update.sh does nothing while this file is here. Delete it to let updates go on."
    } >"$STATE/hold" || { say "failed: docker/demo/state/hold couldn't be written, so the next run tries again" >&2; return 1; }
    say "updates are held until docker/demo/state/hold is deleted"
}

# Puts the image before back. Every step is tried whatever became of the one before, except the
# database's: replacing it under a server that may be running would destroy it.
put_back() {
    local stopped='' running copy log='' wrong=()
    say "putting the image before back"

    say "keeping the failed server's log in docker/demo/state/update-failed.log"
    if keep_log; then
        log=1
    else
        wrong+=("the failed server's log couldn't be kept in docker/demo/state/update-failed.log")
    fi
    mark_swap "$REASON" || say "failed: docker/demo/state/swapping couldn't be written" >&2

    say "stopping the server"
    if compose stop "$SERVICE"; then
        stopped=1
    elif running="$(compose ps --quiet "$SERVICE")" && [ -z "$running" ]; then
        stopped=1
    else
        wrong+=("the new server didn't stop")
    fi

    if ! copy="$(copy_to_put_back)"; then
        wrong+=("the copies of the database beside $DB can't be read, so it wasn't put back")
    elif [ -z "$copy" ]; then
        say "the new server made no copy of the database, so the database stays as it is"
    elif [ -z "$stopped" ]; then
        wrong+=("the server may still be running, so the database wasn't put back: $copy belongs in its place")
    else
        say "putting the database back from $copy"
        # The side files first: they belong to the database that goes. cp writes into the file that is
        # there, which keeps its owner and mode.
        rm -f -- "$DB-wal" "$DB-shm" && cp -- "$copy" "$DB" \
            || wrong+=("the database couldn't be put back: $copy belongs in its place, without the -wal and -shm files")
    fi

    if [ -n "$OLD_COMMIT" ]; then
        say "checking out $OLD_COMMIT, that image's commit"
        checkout "$OLD_COMMIT" || wrong+=("the clone couldn't check $OLD_COMMIT out")
    else
        say "that image doesn't say its commit, so the clone stays where it is"
    fi

    # That commit's compose file may name the image differently. Unread, the name is the new one's.
    read_compose || wrong+=("docker/demo/compose.yaml can't be read")
    name_back || wrong+=("$OLD_IMAGE couldn't be given the name $IMAGE")
    say "starting it"
    compose up -d --wait --wait-timeout "$HEALTHY_LIMIT" || wrong+=("the server didn't get healthy")
    running="$(running_image)" || running=''
    [ "$running" = "$OLD_IMAGE" ] || wrong+=("the server that runs isn't the image before, but ${running:-none}")

    [ "${#wrong[@]}" = 0 ] || printf 'update: failed: %s\n' "${wrong[@]}" >&2
    {
        echo "What failed: $REASON"
        echo "The image that failed: ${NEW_IMAGE:-unknown} (commit ${NEW_COMMIT:-unknown})"
        echo "The image before: $OLD_IMAGE (commit ${OLD_COMMIT:-unknown})"
        [ -z "$log" ] || echo "The failed server's log: docker/demo/state/update-failed.log"
        if [ "${#wrong[@]}" = 0 ]; then
            echo "The image before is back and healthy."
        else
            echo "Not all of putting the image before back worked. The demo needs a look:"
            printf -- '- %s\n' "${wrong[@]}"
        fi
    } | write_hold
    unmark_swap || say "failed: docker/demo/state/swapping couldn't be removed" >&2
}

# Whatever ends the run comes through here: a failed step, a command nobody expected to fail, a signal.
on_exit() {
    local status=$?
    # What puts things back isn't stopped halfway: not by an error, a second signal or a closed output.
    trap - EXIT
    trap '' INT TERM HUP PIPE
    set +eu
    [ "$status" = 0 ] || [ -n "$REASON" ] || { REASON="the script ended unexpectedly while $DOING"; say "failed: $REASON" >&2; }
    case "$PHASE" in
        pulled | checked-out)
            undo_pull
            status=1
            ;;
        swapped)
            put_back
            status=1
            ;;
    esac
    [ -z "$WORK" ] || rm -rf -- "$WORK"
    exit "$status"
}
set_traps() {
    trap on_exit EXIT
    trap 'fail "the run was stopped from outside while $DOING"' INT TERM HUP
    trap '' PIPE
}

# Takes what one run hands to the next: the image before, its commit ("-" without one) and the time the
# update began. Returns 1 when it is something else.
carried() { # carried <image id> <commit> <seconds>
    [ "$#" = 3 ] && [[ "$1" =~ ^sha256:[0-9a-f]{64}$ && "$2" =~ ^(-|[0-9a-f]{40})$ && "$3" =~ ^[0-9]+$ ]] || return 1
    OLD_IMAGE="$1" OLD_COMMIT="${2#-}" STARTED="$3"
}

main() {
    cd "$ROOT"
    case "$#:${1:-}" in
        0:)
            if [ -e "$STATE/hold" ]; then
                say "updates are held. docker/demo/state/hold says why; delete the file to let them go on"
                exit 0
            fi
            set_traps
            need_tools
            [ -d "$STATE" ] || not_started
            take_lock
            read_share
            if [ -e "$STATE/swapping" ]; then
                finish_swap
            else
                look_for_update
            fi
            ;;
        4:--after-checkout)
            shift
            carried "$@" || usage
            PHASE=checked-out
            set_traps
            need_tools
            take_lock
            read_share
            update
            ;;
        *) usage ;;
    esac
}
usage() {
    echo "usage: docker/demo/update.sh" >&2
    exit 2
}

# Read whole before it runs: the checkout replaces this file.
main "$@"
