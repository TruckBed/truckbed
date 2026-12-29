# The demo library

Freely licensed films for a public demo server ([`docker/demo/`](../../docker/demo)) and for the README's scripted screenshots *(planned)*. Only text is tracked: the films and their artwork are fetched, never committed. [`docker/demo/compose.yaml`](../../docker/demo/compose.yaml) says how to run the demo.

## What gets on the list

The rule is a [decision](../../docs/decisions.md#the-demo-library). The demo and the scripted screenshots show nothing else.

- Freely licensed films only, all CC BY: Blender Studio's open movies (Caminandes as a series) and Netflix Open Content's HDR Cosmos Laundromat.
- Left out: CC BY-ND (Agent 327), share-alike works and public domain features.
- A film whose license isn't certain stays out until the maintainer has read it.
- Netflix's file is taken only from the folder that holds the CC BY text.

## Files

| File | What it is |
|---|---|
| [`sources.tsv`](sources.tsv) | Every fetched file: its path, address, checksum, license, the page that states it and its credit line. Its header explains the columns |
| `library/` | The NFO files: titles and descriptions. Each title's description ends with who made it and its license |
| [`build-library.sh`](build-library.sh) | Builds the library from the two above |
| [`test-build-library.sh`](test-build-library.sh) | Runs the script's `--prune` paths on throwaway folders; [the check](../../docs/development.md#the-check) runs it |
| [`CREDITS.md`](CREDITS.md) | Who made each film and its artwork, under which license. Made from the list: don't edit it |

## Building it

```sh
dev/demo/build-library.sh <folder> [--films [--all] [--prune]] [--only <prefix>] [--offline]
dev/demo/build-library.sh --credits [--check]
```

A run copies the NFO files into the folder, fetches the artwork and any subtitles the list names, and puts a black, silent clip of each film's length in the film's place. That is enough for screenshots and a small download. Add `<folder>/movies` as a Movies library and `<folder>/shows` as a Shows library.

| Flag | What it does |
|---|---|
| `--films` | Fetches the films, after printing their size. They take the stand-ins' places |
| `--all` | With `--films`: also the films the list marks `prepared`, which browsers can't show properly as they are. Without it they are left out, and a stand-in of one is removed |
| `--prune` | With `--films`, not with `--only`: at the end, removes every file in `<folder>/movies` and `<folder>/shows` that this run doesn't keep, and the folders left empty |
| `--only <prefix>` | Only the files whose path in the list starts with this |
| `--offline` | Fails instead of fetching anything |
| `--credits` | Writes `CREDITS.md` from the list |
| `--credits --check` | Fails when `CREDITS.md` isn't what the list gives |

- The script needs bash, `sha256sum`, curl to fetch and ffmpeg to make stand-ins. It runs on the host and in the dev image.
- Every fetched file is checked against its SHA-256. Run a failed run again: it goes on with what is missing.
- Without `--films`, a file in a film's place that isn't a stand-in is left alone.
- **`--prune` takes the two folders for the script's own:** a file you put there goes too. It refuses a folder that holds other files and none of the listed ones.
- After a change to the list, run `--credits` and commit `CREDITS.md`; the check fails otherwise.

## Left out, and why

Checked twice: every checksum, the video host's license label for the seven films whose license is read there, and the license text in Netflix's folder and the format of its file.

- Six films are left out, with their artwork and NFO files, until the maintainer has read their licenses:
  - Elephants Dream: CC BY 2.5 is from Wikimedia Commons, which is said to point at extra terms for screening and broadcasting.
  - Glass Half and Sprite Fright: their pages say 3.0 and 1.0, their credits 4.0.
  - Meridian: its own credits say all rights reserved, beside the CC BY 4.0 text in its folder. No artwork of it was found under a stated license.
  - Llama Drama: only a third party's upload at archive.org has the file. It states CC BY 3.0, as the film does.
  - Gran Dillama: labeled share-alike on Wikimedia Commons, CC BY 3.0 in its own end credits.
- Singularity is left out: its project page is said to state CC BY 4.0, and the studio's video host labels it share-alike with downloads off.
- Netflix's HDR Cosmos Laundromat can't be shown as HDR as its file is, and making qualities ahead of time would treat it as ordinary video. The maintainer wants it and Meridian in real HDR and will look for other sources; until then the list keeps its row, and `--films` leaves it out unless `--all` is given.
- No subtitles: Sintel's are on the site that turns agents away. Of the films left out, Sprite Fright's captions state no license, and the dev image's ffmpeg reads nothing from Meridian's EBU STL files.

## Open

- The studio's own site, unlike its video host, turns AI agents away in its `robots.txt`. The maintainer has read its terms page, which puts what the site holds under CC BY 4.0 unless it says otherwise: that is the license of the artwork and of The Daily Dweebs. The pages of Coffee Run, Spring and Wing It! have not yet been read by the maintainer, and are said to state CC BY 4.0 too. The script fetches 21 artwork files from the site.
- Caminandes is a series of one episode, Llamigos, until the other two return.
- The credit lines of Big Buck Bunny, Cosmos Laundromat, Hero, The Daily Dweebs and Caminandes were put together from the films' credits, not taken from a wording their makers ask for.
- Hero is 720p, the most the video host offers, and Big Buck Bunny is the 60 fps version: its 24 fps one stops at 720p.
- A wrong checksum, a missing tool and an interrupted fetch were tried by hand; `dev/demo/test-build-library.sh` runs only the paths of `--prune`.
- A run without `--prune` into a folder of somebody's own films puts the list's files beside them, and a later run with `--prune` then takes the folder for the script's and removes the others.
- No container has been started from the demo's compose file, and the proxy range in `docker/demo/local.env.example` is Docker's usual one, not tried behind a proxy.
- The series' `tvshow.nfo` (`library/shows/`) still describes Caminandes as three cartoons and gives the license of the two that are left out.
