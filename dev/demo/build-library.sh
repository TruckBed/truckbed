#!/usr/bin/env bash
# Builds the demo library: freely licensed films, for the public demo and the README's screenshots.
#
#   dev/demo/build-library.sh <folder> [--films [--all] [--prune]] [--only <prefix>] [--offline]
#   dev/demo/build-library.sh --credits [--check]
#
# dev/demo/sources.tsv lists every file with its address, checksum and license; dev/demo/library/
# holds the NFO files. A run copies the NFO files into <folder>, fetches the artwork and the
# subtitles, and makes a black, silent clip of each film's length in the film's place: enough for
# screenshots, and a small download. It leaves two folders to add as libraries: <folder>/movies
# (Movies) and <folder>/shows (Shows).
#
#   --films            fetch the films, after printing their size. They take the stand-ins' places
#   --all              with --films: also the films marked `prepared` in the list, which browsers
#                      can't show properly as they are. Without it they are left out, and a
#                      stand-in of one is removed
#   --prune            with --films: at the end, remove every file in <folder>/movies and <folder>/shows
#                      that this run doesn't keep there, and the folders left empty. It keeps what the
#                      list and dev/demo/library/ name, so a film taken off the list goes, and so does
#                      a film marked `prepared` without --all. Not with --only
#   --only <prefix>    only the files whose path in the list starts with this
#   --offline          fail instead of fetching anything
#   --credits          write dev/demo/CREDITS.md from the list
#   --credits --check  fail when dev/demo/CREDITS.md isn't what the list gives
#
# Every fetched file is checked against its SHA-256 and moved into place afterward, so what a run puts
# at a final path is whole and the listed file. A run that failed is run again: it goes on with what
# is missing. Without --films a file in a film's place that isn't a stand-in is left alone.
#
# --prune takes the two folders for this script's own: a file somebody else put there goes too. A folder
# that holds other files and none of the listed ones was never built by this script. It is refused before
# anything is written to it. A run that fails before its last step has removed nothing. A link is removed
# as a link, and what it points at stays.
#
# Needs bash, sha256sum, curl to fetch and ffmpeg to make stand-ins. Runs on the host and in the dev
# image.
set -euo pipefail
export LC_ALL=C

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SOURCES="$HERE/sources.tsv"
NFOS="$HERE/library"
CREDITS="$HERE/CREDITS.md"
COLUMNS_LINE=$'path\turl\tsha256\tbytes\tseconds\tkind\tlicense\tlicense_url\tcredit\tneeds'
AGENT="truckbed-demo-library (+https://github.com/ForeverFreed/truckbed)"

die() { echo "build-library: $*" >&2; exit 1; }
usage() {
    echo "usage: dev/demo/build-library.sh <folder> [--films [--all] [--prune]] [--only <prefix>] [--offline]" >&2
    echo "       dev/demo/build-library.sh --credits [--check]" >&2
    exit 2
}
need() { command -v "$1" >/dev/null 2>&1 || die "$1 is needed to $2, and it isn't installed"; }

OUT='' ONLY='' FILMS='' ALL='' PRUNE='' OFFLINE='' WRITE_CREDITS='' CHECK=''
while [ "$#" -gt 0 ]; do
    case "$1" in
        --films) FILMS=1 ;;
        --all) ALL=1 ;;
        --prune) PRUNE=1 ;;
        --offline) OFFLINE=1 ;;
        --only) [ -n "${2:-}" ] || usage; ONLY="$2"; shift ;;
        --credits) WRITE_CREDITS=1 ;;
        --check) CHECK=1 ;;
        -*) usage ;;
        *) [ -z "$OUT" ] && [ -n "$1" ] || usage; OUT="$1" ;;
    esac
    shift
done
if [ -n "$WRITE_CREDITS" ]; then
    [ -z "$OUT$ONLY$FILMS$ALL$PRUNE$OFFLINE" ] || usage
else
    [ -n "$OUT" ] && [ -z "$CHECK" ] || usage
    [ -z "$ALL$PRUNE" ] || [ -n "$FILMS" ] || usage
    [ -z "$PRUNE" ] || [ -z "$ONLY" ] || usage
fi

# ---- the list ---------------------------------------------------------------------------------

# The address of a license's text. Only CC BY has one here: a share-alike, non-commercial or
# no-derivatives work doesn't belong in the list (docs/decisions.md, "The demo library").
license_text() {
    [[ "$1" =~ ^CC\ BY\ ([1-4]\.[0-9])$ ]] || return 1
    echo "https://creativecommons.org/licenses/by/${BASH_REMATCH[1]}/"
}

PATHS=() URLS=() SUMS=() SIZES=() SECONDS_=() KINDS=() LICENSES=() LICENSE_URLS=() CREDIT_LINES=() NEEDS=()
read_sources() {
    local line number=0 header='' last='' fields
    while IFS= read -r line || [ -n "$line" ]; do
        number=$((number + 1))
        case "$line" in '#'* | '') continue ;; esac
        if [ -z "$header" ]; then
            header="$line"
            [ "$header" = "$COLUMNS_LINE" ] || die "$SOURCES:$number: the first line doesn't name the columns"
            continue
        fi
        local bad="$SOURCES:$number:"
        IFS=$'\t' read -r -a fields <<<"$line"
        [ "${#fields[@]}" -eq 10 ] && [[ "$line" != *$'\t\t'* ]] || die "$bad needs 10 columns, none of them empty"
        [[ "${fields[0]}" =~ ^(movies|shows)/ && "/${fields[0]}/" != */../* ]] || die "$bad the path has to be in movies/ or shows/"
        # One spelling for one file: --prune compares paths.
        [[ "/${fields[0]}/" != *//* && "/${fields[0]}/" != */./* ]] || die "$bad the path has an empty part or a dot for one"
        [[ "${fields[0]}" > "$last" ]] || die "$bad the rows aren't sorted by path"
        [[ "${fields[1]}" == https://* ]] || die "$bad the address isn't https"
        [[ "${fields[2]}" =~ ^[0-9a-f]{64}$ ]] || die "$bad the checksum isn't a SHA-256"
        [[ "${fields[3]}" =~ ^[1-9][0-9]*$ ]] || die "$bad the size isn't a number"
        case "${fields[5]}" in
            film) [[ "${fields[4]}" =~ ^[1-9][0-9]*$ && "${fields[0]}" == *.mp4 ]] || die "$bad a film is an .mp4 with a running time" ;;
            art | subtitle) [ "${fields[4]}" = - ] || die "$bad only a film has a running time" ;;
            *) die "$bad unknown kind \"${fields[5]}\"" ;;
        esac
        license_text "${fields[6]}" >/dev/null || die "$bad \"${fields[6]}\" isn't a CC BY license with its version"
        case "${fields[9]}" in - | prepared) ;; *) die "$bad unknown need \"${fields[9]}\"" ;; esac
        last="${fields[0]}"
        PATHS+=("${fields[0]}") URLS+=("${fields[1]}") SUMS+=("${fields[2]}") SIZES+=("${fields[3]}")
        SECONDS_+=("${fields[4]}") KINDS+=("${fields[5]}") LICENSES+=("${fields[6]}")
        LICENSE_URLS+=("${fields[7]}") CREDIT_LINES+=("${fields[8]}") NEEDS+=("${fields[9]}")
    done <"$SOURCES"
    [ "${#PATHS[@]}" -gt 0 ] || die "$SOURCES lists nothing"
}

# ---- the credits ------------------------------------------------------------------------------

credits() {
    cat <<'EOF'
# Credits

<!-- Made from dev/demo/sources.tsv by `dev/demo/build-library.sh --credits`. Don't edit it by hand. -->

The films and the artwork TruckBed's public demo and screenshots show, who made them and the license each is under. TruckBed changes how they look: it resizes the images, and it repackages the films or shows them in lower qualities.

"Stated on" leads to the page the license was read on. Where that is a film's own page, the statement can be in the film's end credits. The plots shown in the app are TruckBed's own words.
EOF
    local i title last='' what rest n
    # What a title's files are and the rest of their line. Files with the same rest share a line.
    local -a kinds=() rests=()
    for i in "${!PATHS[@]}" end; do
        title=''
        if [ "$i" != end ]; then
            title="${PATHS[$i]#*/}"
            title="${title%%/*}"
        fi
        if [ "$title" != "$last" ]; then
            for n in "${!rests[@]}"; do printf -- '- **%s:** %s\n' "${kinds[$n]}" "${rests[$n]}"; done
            kinds=() rests=()
            [ -z "$title" ] || printf '\n## %s\n\n' "$title"
            last="$title"
        fi
        [ "$i" != end ] || break
        what="$(basename "${PATHS[$i]}")"
        what="${what%.*}"
        case "${KINDS[$i]}:$what" in
            film:*) [[ "${PATHS[$i]}" == shows/* ]] || what=Film ;;
            subtitle:*) what=Subtitles ;;
            *:poster) what=Poster ;;
            *:fanart) what=Backdrop ;;
            *) what="Picture of ${what%-thumb}" ;;
        esac
        rest="${CREDIT_LINES[$i]}. [${LICENSES[$i]}]($(license_text "${LICENSES[$i]}")), stated on <${LICENSE_URLS[$i]}>"
        for n in "${!rests[@]}"; do
            [ "${rests[$n]}" != "$rest" ] || { kinds[n]+=", $what"; continue 2; }
        done
        kinds+=("$what") rests+=("$rest")
    done
}

# ---- files ------------------------------------------------------------------------------------

TMP=''
cleanup() { [ -z "$TMP" ] || rm -f -- "$TMP"; }
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# A new, uniquely named file in the folder of $1, in TMP. Hidden, so a scan never takes it for media.
new_temp() {
    mkdir -p -- "$(dirname -- "$1")"
    TMP="$(mktemp -- "$(dirname -- "$1")/.build-library.XXXXXXXX")"
}
# Moves the finished TMP to $1. mktemp's files are private; the server may run as another user.
put() {
    chmod 644 -- "$TMP"
    mv -f -- "$TMP" "$1"
    TMP=''
}

sum_of() { local sum; sum="$(sha256sum <"$1")"; echo "${sum%% *}"; }
# Whether the file at $1 is the one row $2 lists. The size first: it is free.
is_listed() { [ -f "$1" ] && [ "$(stat -c %s -- "$1")" = "${SIZES[$2]}" ] && [ "$(sum_of "$1")" = "${SUMS[$2]}" ]; }

# A stand-in says so in its comment tag, which ffmpeg writes near the start of the file.
STAND_IN='TruckBed stand-in, not the film'
is_stand_in() { [ -f "$1" ] && grep -aqF -- "$STAND_IN$2" < <(head -c 1048576 -- "$1"); }

fetch() { # fetch <row> <destination>
    local got
    [ -z "$OFFLINE" ] || die "--offline: ${PATHS[$1]} is missing or isn't the listed file, and would have to be fetched"
    need curl "fetch files"
    echo "fetching ${PATHS[$1]} ($(size "${SIZES[$1]}"))"
    new_temp "$2"
    # One more try, after the time the host asks for. A stalled transfer ends.
    curl --fail --silent --show-error --location --proto '=https' --user-agent "$AGENT" --retry 1 --retry-max-time 600 \
        --connect-timeout 30 --speed-limit 1024 --speed-time 120 --output "$TMP" -- "${URLS[$1]}" \
        || die "couldn't fetch ${URLS[$1]}"
    got="$(sum_of "$TMP")"
    [ "$got" = "${SUMS[$1]}" ] || die "${PATHS[$1]}: ${URLS[$1]} has the checksum $got, and the list says ${SUMS[$1]}"
    put "$2"
    fetched=$((fetched + 1))
}

make_stand_in() { # make_stand_in <row> <destination>
    need ffmpeg "make stand-ins"
    echo "stand-in ${PATHS[$1]} (${SECONDS_[$1]} s)"
    new_temp "$2"
    # One frame a second, a keyframe every 6 s, and the tags ahead of the video.
    ffmpeg -nostdin -hide_banner -loglevel error -y \
        -f lavfi -i "color=c=black:s=1920x1080:r=1" -f lavfi -i "anullsrc=r=48000:cl=stereo" -t "${SECONDS_[$1]}" \
        -c:v libx264 -preset veryfast -tune stillimage -g 6 -pix_fmt yuv420p -c:a aac -b:a 8k \
        -metadata comment="$STAND_IN: ${SECONDS_[$1]} s" -movflags +faststart -f mp4 "$TMP" \
        || die "ffmpeg couldn't make the stand-in for ${PATHS[$1]}"
    is_stand_in "$TMP" ": ${SECONDS_[$1]} s" || die "the stand-in for ${PATHS[$1]} doesn't say that it is one"
    put "$2"
    made=$((made + 1))
}

size() { # size <bytes>, rounded, in the units download pages use
    local hundredths=$((($1 + 5000000) / 10000000))
    if [ "$hundredths" -ge 100 ]; then
        printf '%d.%02d GB' $((hundredths / 100)) $((hundredths % 100))
    elif [ "$1" -ge 999500 ]; then
        printf '%d MB' $((($1 + 500000) / 1000000))
    else
        printf '%d kB' $((($1 + 500) / 1000))
    fi
}

# Whether row $1 is a film that --films leaves out unless --all is given.
is_left_out() { [ "${KINDS[$1]}" = film ] && [ "${NEEDS[$1]}" = prepared ] && [ -z "$ALL" ]; }
# Whether the library holds the NFO file $1 as it is beside this script.
is_our_nfo() { [ -f "$OUT/$1" ] && [ "$(sum_of "$NFOS/$1")" = "$(sum_of "$OUT/$1")" ]; }

# ---- what this run doesn't keep ---------------------------------------------------------------

# The paths this run keeps, as keys, and the files in movies/ and shows/ that aren't among them.
declare -A KEEP=()
EXTRA=()

keep() { # keep <path>
    local folder="$1"
    KEEP["$1"]=1
    while [[ "$folder" == */* ]]; do
        folder="${folder%/*}"
        no_link "$folder"
    done
}
no_link() { [ ! -L "$OUT/$1" ] || die "--prune: $OUT/$1 is a link, and --prune doesn't look behind one, so nothing was removed"; }

# Puts everything that isn't a folder and isn't kept into EXTRA. find lists a link and doesn't follow it.
find_extra() {
    local top path paths
    EXTRA=()
    for top in movies shows; do
        [ -e "$OUT/$top" ] || continue
        mapfile -d '' -t paths < <(find "$OUT/$top" -mindepth 1 ! -type d -printf "$top/%P\0")
        # Half a listing says nothing about the rest.
        wait "$!" || die "--prune: $OUT/$top can't be read whole, so nothing was removed"
        for path in "${paths[@]}"; do
            [ -n "${KEEP["$path"]:-}" ] || EXTRA+=("$path")
        done
    done
}

# Runs before anything is written: a refused run that had put its files among somebody's own films would
# find them there the next time, and take the folder for one it built.
check_prune() {
    local i path
    no_link movies
    no_link shows
    for path in "${NFO_PATHS[@]}"; do keep "$path"; done
    for i in "${!PATHS[@]}"; do is_left_out "$i" || keep "${PATHS[$i]}"; done
    find_extra
    [ "${#EXTRA[@]}" -gt 0 ] || return 0
    for path in "${NFO_PATHS[@]}"; do ! is_our_nfo "$path" || return 0; done
    for i in "${!PATHS[@]}"; do is_left_out "$i" || ! is_listed "$OUT/${PATHS[$i]}" "$i" || return 0; done
    die "--prune: this script never built $OUT. It holds none of the files a run keeps and ${#EXTRA[@]} others, such as $(shown "${EXTRA[0]}"), so nothing was removed"
}

# A path in one line, whatever is in it.
shown() { echo "${1//[[:cntrl:]]/?}"; }

# The last step of a run.
prune() {
    local top path folders
    find_extra
    for path in "${EXTRA[@]}"; do
        rm -f -- "$OUT/$path" || die "$(shown "$path") couldn't be removed. The next run with --prune goes on"
        echo "removed $(shown "$path")"
        removed=$((removed + 1))
    done
    for top in movies shows; do
        [ -d "$OUT/$top" ] || continue
        # Deepest first. movies/ and shows/ themselves stay: they are a server's library folders.
        mapfile -d '' -t folders < <(find "$OUT/$top" -mindepth 1 -depth -type d -printf "$top/%P\0")
        wait "$!" || die "--prune: $OUT/$top can't be read whole, so its empty folders stay"
        for path in "${folders[@]}"; do
            [ -z "$(find "$OUT/$path" -mindepth 1 -maxdepth 1 -print -quit)" ] || continue
            rmdir -- "$OUT/$path" || die "the folder $(shown "$path") couldn't be removed. The next run with --prune goes on"
            echo "removed the empty folder $(shown "$path")"
            emptied=$((emptied + 1))
        done
    done
}

# ---- the run ----------------------------------------------------------------------------------

need sha256sum "check files"
read_sources

if [ -n "$WRITE_CREDITS" ]; then
    if [ -n "$CHECK" ]; then
        [ "$(credits)" = "$(cat -- "$CREDITS" 2>/dev/null)" ] \
            || die "dev/demo/CREDITS.md isn't what the list gives: run dev/demo/build-library.sh --credits"
        echo "credits: up to date"
    else
        new_temp "$CREDITS"
        credits >"$TMP"
        put "$CREDITS"
        echo "wrote dev/demo/CREDITS.md"
    fi
    exit 0
fi

fetched=0 made=0 copied=0 removed=0 emptied=0 films=() missing=() missing_bytes=0 films_bytes=0 rows=0
mapfile -d '' -t NFO_PATHS < <(find "$NFOS" -type f -name '*.nfo' -printf '%P\0' | sort -z)
wait "$!" || die "the NFO files in $NFOS can't be read"
[ -z "$PRUNE" ] || check_prune
mkdir -p -- "$OUT"

for path in "${NFO_PATHS[@]}"; do
    [[ "$path" == "$ONLY"* ]] || continue
    if ! is_our_nfo "$path"; then
        new_temp "$OUT/$path"
        cat -- "$NFOS/$path" >"$TMP"
        put "$OUT/$path"
        copied=$((copied + 1))
    fi
done

for i in "${!PATHS[@]}"; do
    [[ "${PATHS[$i]}" == "$ONLY"* ]] || continue
    rows=$((rows + 1))
    file="$OUT/${PATHS[$i]}"
    if [ "${KINDS[$i]}" != film ]; then
        is_listed "$file" "$i" || fetch "$i" "$file"
    elif [ -z "$FILMS" ]; then
        if [ ! -f "$file" ] || { is_stand_in "$file" '' && ! is_stand_in "$file" ": ${SECONDS_[$i]} s"; }; then
            make_stand_in "$i" "$file"
        fi
    elif is_left_out "$i"; then
        # Nobody should find a black clip among films. --prune removes whatever is there, at the end.
        if [ -z "$PRUNE" ] && is_stand_in "$file" ''; then
            rm -f -- "$file"
            echo "removed the stand-in ${PATHS[$i]}: with --films it comes with --all"
        fi
    else
        films+=("$i") films_bytes=$((films_bytes + SIZES[i]))
        is_listed "$file" "$i" || missing+=("$i") missing_bytes=$((missing_bytes + SIZES[i]))
    fi
done
[ "$rows" -gt 0 ] || die "nothing in the list starts with \"$ONLY\""

if [ -n "$FILMS" ]; then
    echo "films: ${#films[@]}, $(size "$films_bytes"); to fetch: ${#missing[@]}, $(size "$missing_bytes")"
    for i in "${missing[@]}"; do fetch "$i" "$OUT/${PATHS[$i]}"; done
fi
pruned=''
if [ -n "$PRUNE" ]; then
    prune
    pruned=', nothing to remove'
    [ "$((removed + emptied))" = 0 ] || pruned=", $removed files and $emptied folders removed"
fi
echo "done: $rows files listed, $fetched fetched, $made stand-ins made, $copied NFO files copied$pruned"
