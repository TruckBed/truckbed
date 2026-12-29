#!/usr/bin/env bash
# Runs build-library.sh --prune through its paths, on folders made here and thrown away.
#
#   dev/demo/test-build-library.sh
#
# build-library.sh reads its list and its NFO files from its own folder, so each case gets a copy of it
# with a small list of its own. The listed files are made here, with their real checksums, and put where
# a fetch would put them: every run is --offline, and one that calls curl or ffmpeg fails its case. A case
# compares the whole library folder, byte for byte, with what it should hold, and the exit status. Runs on
# the host and in the dev image, as a user who isn't root.
set -euo pipefail
export LC_ALL=C

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[ "$(id -u)" != 0 ] || { echo "test-build-library: root may read and remove everything, so two cases can't run as root" >&2; exit 1; }

T="$(mktemp -d)"
# Folders go once they are empty, as in build-library.sh.
clean_up() {
    chmod -R u+rwX -- "$T"
    find "$T" ! -type d -delete
    find "$T" -depth -type d -exec rmdir -- {} +
}
trap clean_up EXIT

# ---- the files --------------------------------------------------------------------------------

DROPPED='movies/Dropped (2002)/'
HDR='movies/HDR (2003)/HDR (2003).mp4'
KEPT='movies/Kept (2001)/Kept (2001).mp4'
SERIES='shows/Series (2004)/'
# Path, kind and need of every row, sorted as the list has to be.
ROWS=(
    "${DROPPED}Dropped (2002).en.srt|subtitle|-"
    "${DROPPED}Dropped (2002).mp4|film|-"
    "${DROPPED}fanart.jpg|art|-"
    "${DROPPED}poster.jpg|art|-"
    "$HDR|film|prepared"
    "movies/HDR (2003)/poster.jpg|art|-"
    "$KEPT|film|-"
    "movies/Kept (2001)/poster.jpg|art|-"
    "${SERIES}Season 01/Series - S01E01.mp4|film|-"
    "${SERIES}poster.jpg|art|-"
)
NFOS=(
    "${DROPPED}Dropped (2002).nfo"
    'movies/HDR (2003)/HDR (2003).nfo'
    'movies/Kept (2001)/Kept (2001).nfo'
    "${SERIES}tvshow.nfo"
)
file() { # file <path> <content>
    mkdir -p -- "$(dirname -- "$1")"
    printf '%s\n' "$2" >"$1"
}
for row in "${ROWS[@]}"; do file "$T/files/${row%%|*}" "the listed file ${row%%|*}"; done
for nfo in "${NFOS[@]}"; do file "$T/files/$nfo" "<title>$nfo</title>"; done

mkdir "$T/bin"
for tool in curl ffmpeg; do
    printf '#!/usr/bin/env bash\necho "%s was called: $*" >>"%s"\nexit 1\n' "$tool" "$T/called" >"$T/bin/$tool"
    chmod +x "$T/bin/$tool"
done

# ---- the cases --------------------------------------------------------------------------------

begun=0 failed=0 name='' wrong=()

# A list with every row, and the library a run with --films made from it.
begin() { # begin <the case's name>
    name="$1" wrong=()
    begun=$((begun + 1))
    CLONE="$T/$begun/dev/demo" MEDIA="$T/$begun/media" OUTSIDE="$T/$begun/outside"
    mkdir -p "$CLONE" "$MEDIA"
    cp "$HERE/build-library.sh" "$CLONE/"
    place "$MEDIA" "$HDR"
    list
}
left_out() { # left_out <path> [<how the paths left out start>...]
    local path="$1" start
    shift
    for start in "$@"; do [[ "$path" != "$start"* ]] || return 0; done
    return 1
}
# Puts the files of the full list in a folder.
place() { # place <folder> [<how the paths left out start>...]
    local folder="$1" path
    shift
    for path in "${ROWS[@]%%|*}" "${NFOS[@]}"; do
        left_out "$path" "$@" && continue
        mkdir -p -- "$(dirname -- "$folder/$path")"
        cp -- "$T/files/$path" "$folder/$path"
    done
}
# Writes the list and the NFO files beside the script.
list() { # list [<how the paths left out start>...]
    local row path kind need seconds sum nfo
    {
        printf 'path\turl\tsha256\tbytes\tseconds\tkind\tlicense\tlicense_url\tcredit\tneeds\n'
        for row in "${ROWS[@]}"; do
            IFS='|' read -r path kind need <<<"$row"
            left_out "$path" "$@" && continue
            sum="$(sha256sum <"$T/files/$path")"
            seconds=-
            [ "$kind" != film ] || seconds=60
            printf '%s\t' "$path" "https://demo.example.org/$begun" "${sum%% *}" "$(stat -c %s -- "$T/files/$path")" "$seconds" \
                "$kind" 'CC BY 4.0' https://demo.example.org/license 'Somebody'
            printf '%s\n' "$need"
        done
    } >"$CLONE/sources.tsv"
    for nfo in "${NFOS[@]}"; do
        if left_out "$nfo" "$@"; then
            rm -f -- "$CLONE/library/$nfo"
        else
            mkdir -p -- "$(dirname -- "$CLONE/library/$nfo")"
            cp -- "$T/files/$nfo" "$CLONE/library/$nfo"
        fi
    done
}

run() { # run <expected status> [arguments], on the library folder where MEDIA names one
    local expected="$1" status=0
    shift
    rm -f "$T/called"
    PATH="$T/bin:$PATH" "$CLONE/build-library.sh" ${MEDIA:+"$MEDIA"} "$@" >"$T/output" 2>&1 </dev/null || status=$?
    [ "$status" = "$expected" ] || wrong+=("it ended with status $status, not $expected")
    [ ! -e "$T/called" ] || wrong+=("$(cat "$T/called")")
}

# Everything in a folder, a line each: folders, links with where they point, files with their checksum.
tree() { (cd "$1" && find . -mindepth 1 \( -type d -printf 'folder %p\n' \) -o \( -type l -printf 'link %p -> %l\n' \) -o -exec sha256sum {} + | sort); }
is() { # is <folder> <what tree should print of it>
    diff -u --label expected --label found <(echo "$2") <(tree "$1") >"$T/diff" \
        || wrong+=("$(basename "$1") isn't what it should be:"$'\n'"$(cat "$T/diff")")
}
# The library folder holds the full list's files but these, and nothing else.
holds_all_but() { # holds_all_but [<how the paths left out start>...]
    place "$T/$begun/want" "$@"
    is "$MEDIA" "$(tree "$T/$begun/want")"
}
says() { # says <text>...: in the output
    local text
    for text in "$@"; do grep -qF -- "$text" "$T/output" || wrong+=("it doesn't say \"$text\""); done
}
ends_with() { # ends_with <text>: the last line does
    [[ "$(tail -n 1 "$T/output")" == *"$1" ]] || wrong+=("its last line doesn't end with \"$1\"")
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

PRUNE=(--films --offline --prune)

begin "a film the list dropped goes with its pictures, subtitles, NFO file and folder"
list "$DROPPED"
run 0 "${PRUNE[@]}"
holds_all_but "$DROPPED" "$HDR"
says "removed ${DROPPED}Dropped (2002).mp4" "removed ${DROPPED}Dropped (2002).nfo" "removed ${DROPPED}poster.jpg" \
    "removed ${DROPPED}fanart.jpg" "removed ${DROPPED}Dropped (2002).en.srt" "removed the empty folder ${DROPPED%/}"
ends_with ", 5 files and 1 folders removed"
end

begin "without --prune what the list dropped stays"
list "$DROPPED"
before="$(tree "$MEDIA")"
run 0 --films --offline
is "$MEDIA" "$before"
end

begin "a film marked prepared goes without --all, its poster and NFO file stay"
cp -- "$T/files/$HDR" "$MEDIA/$HDR"
run 0 "${PRUNE[@]}"
holds_all_but "$HDR"
says "removed $HDR"
ends_with ", 1 files and 0 folders removed"
end

begin "a film marked prepared stays with --all"
cp -- "$T/files/$HDR" "$MEDIA/$HDR"
run 0 "${PRUNE[@]}" --all
holds_all_but
ends_with ", nothing to remove"
end

begin "what an interrupted run left goes"
file "$MEDIA/movies/Kept (2001)/.build-library.aB3dE6gH" "half a film"
file "$MEDIA/shows/Another/Season 01/.build-library.12345678" "half a film"
run 0 "${PRUNE[@]}"
holds_all_but "$HDR"
says "removed movies/Kept (2001)/.build-library.aB3dE6gH" "removed the empty folder shows/Another/Season 01"
ends_with ", 2 files and 2 folders removed"
end

begin "a second run removes nothing and says so"
list "$DROPPED"
run 0 "${PRUNE[@]}"
run 0 "${PRUNE[@]}"
holds_all_but "$DROPPED" "$HDR"
ends_with ", nothing to remove"
end

begin "files outside movies and shows stay"
file "$MEDIA/notes.txt" "mine"
file "$MEDIA/.build-library.12345678" "mine"
file "$MEDIA/movies-of-mine/a.mp4" "mine"
file "$MEDIA/music/movies/a.mp4" "mine"
mkdir "$MEDIA/empty"
before="$(tree "$MEDIA")"
run 0 "${PRUNE[@]}"
is "$MEDIA" "$before"
ends_with ", nothing to remove"
end

begin "a link goes, and what it points at stays"
file "$OUTSIDE/films/a.mp4" "mine"
file "$OUTSIDE/b.mp4" "mine"
before="$(tree "$OUTSIDE")"
ln -s "$OUTSIDE/films" "$MEDIA/movies/a folder"
ln -s "$OUTSIDE/b.mp4" "$MEDIA/movies/a file.mp4"
ln -s "$OUTSIDE/nothing" "$MEDIA/shows/nothing"
run 0 "${PRUNE[@]}"
holds_all_but "$HDR"
is "$OUTSIDE" "$before"
ends_with ", 3 files and 0 folders removed"
end

begin "names a shell would read as something else"
file "$MEDIA/movies/two"$'\n'"lines/*" "a"
file "$MEDIA/movies/-rf" "b"
file "$MEDIA/movies/\$(touch x) [a]'\"\\/ .mp4" "c"
run 0 "${PRUNE[@]}"
holds_all_but "$HDR"
says "removed movies/two?lines/*"
ends_with ", 3 files and 2 folders removed"
end

begin "the last title of shows was dropped: the folder shows stays, for the server's library"
list "$SERIES"
run 0 "${PRUNE[@]}"
mkdir -p "$T/$begun/want/shows"
holds_all_but "$SERIES" "$HDR"
end

# Somebody's own films, one of them where the list has a film too.
own_films() {
    MEDIA="$T/$begun/own"
    file "$MEDIA/movies/Holiday (2019)/Holiday (2019).mkv" "mine"
    file "$MEDIA/shows/Birthdays/Season 01/a.mkv" "mine"
    file "$MEDIA/$KEPT" "mine, by the same name"
}
begin "a folder this script never built: refused, nothing removed and nothing added, twice"
own_films
before="$(tree "$MEDIA")"
for _ in 1 2; do
    run 1 "${PRUNE[@]}"
    says "never built" "nothing was removed"
    is "$MEDIA" "$before"
done
end

begin "a folder this script never built, and a list that needs no fetch: refused as well, twice"
own_films
# Only the film that is left out without --all, and its NFO file.
list "$DROPPED" "$KEPT" "movies/HDR (2003)/poster" "movies/Kept" "$SERIES"
before="$(tree "$MEDIA")"
for _ in 1 2; do
    run 1 "${PRUNE[@]}"
    says "never built" "nothing was removed"
    is "$MEDIA" "$before"
done
end

begin "a new folder, and a file would have to be fetched: fails"
MEDIA="$T/$begun/new"
mkdir "$MEDIA"
run 1 "${PRUNE[@]}"
says "--offline:"
! grep -q '^removed' "$T/output" || wrong+=("it says that it removed something")
end

begin "a listed file is missing: fails, nothing removed"
list "$DROPPED"
rm -- "$MEDIA/${SERIES}Season 01/Series - S01E01.mp4"
file "$MEDIA/$HDR" "TruckBed stand-in, not the film: 60 s"
file "$MEDIA/movies/.build-library.12345678" "half a film"
before="$(tree "$MEDIA")"
run 1 "${PRUNE[@]}"
says "--offline: ${SERIES}Season 01/Series - S01E01.mp4"
is "$MEDIA" "$before"
end

begin "a listed film is another file: fails, nothing removed"
list "$DROPPED"
file "$MEDIA/$KEPT" "not the listed file"
before="$(tree "$MEDIA")"
run 1 "${PRUNE[@]}"
says "--offline: $KEPT"
is "$MEDIA" "$before"
end

begin "a folder in it can't be read: fails, nothing removed"
list "$DROPPED"
file "$MEDIA/movies/Locked/a.mp4" "a"
before="$(tree "$MEDIA")"
chmod 000 "$MEDIA/movies/Locked"
run 1 "${PRUNE[@]}"
chmod 755 "$MEDIA/movies/Locked"
says "can't be read" "nothing was removed"
is "$MEDIA" "$before"
end

begin "a file can't be removed: fails and names it, and the next run goes on"
list "$DROPPED"
chmod 555 "$MEDIA/${DROPPED%/}"
run 1 "${PRUNE[@]}"
says "couldn't be removed" "$DROPPED"
chmod 755 "$MEDIA/${DROPPED%/}"
run 0 "${PRUNE[@]}"
holds_all_but "$DROPPED" "$HDR"
end

begin "the NFO files beside the script can't be read: fails, nothing removed"
mv "$CLONE/library" "$CLONE/elsewhere"
before="$(tree "$MEDIA")"
run 1 "${PRUNE[@]}"
is "$MEDIA" "$before"
end

for link in "movies" "movies/Kept (2001)"; do
    begin "the library's own folder $link is a link: refused, nothing removed"
    list "$DROPPED"
    mkdir "$OUTSIDE"
    mv -- "$MEDIA/$link" "$OUTSIDE/moved"
    ln -s "$OUTSIDE/moved" "$MEDIA/$link"
    before="$(tree "$MEDIA")" outside="$(tree "$OUTSIDE")"
    run 1 "${PRUNE[@]}"
    says "$link is a link" "nothing was removed"
    is "$MEDIA" "$before"
    is "$OUTSIDE" "$outside"
    end
done

for spelled in "movies/Kept (2001)//Kept (2001).mp4" "movies/Kept (2001)/./Kept (2001).mp4"; do
    begin "the list spells a path as $spelled: refused, nothing removed"
    sed -i "s|^$KEPT|$spelled|" "$CLONE/sources.tsv"
    before="$(tree "$MEDIA")"
    run 1 "${PRUNE[@]}"
    says "an empty part or a dot"
    is "$MEDIA" "$before"
    end
done

for arguments in "--prune" "--prune --offline" "--films --prune --offline --only movies/"; do
    begin "$arguments: usage, nothing removed"
    list "$DROPPED"
    before="$(tree "$MEDIA")"
    # shellcheck disable=SC2086 # several arguments
    run 2 $arguments
    says "usage:"
    is "$MEDIA" "$before"
    end
done

begin "--credits --prune: usage, nothing written"
MEDIA=''
run 2 --credits --prune
says "usage:"
[ ! -e "$CLONE/CREDITS.md" ] || wrong+=("it wrote the credits")
end

[ -z "$name" ] || { echo "test-build-library: the case \"$name\" didn't end" >&2; exit 1; }
if [ "$failed" -gt 0 ]; then
    echo "test-build-library: $failed of $begun cases failed" >&2
    exit 1
fi
echo "test-build-library: $begun cases passed"
