For a machine that can't convert video as fast as it plays: make the qualities of your videos once, into a folder, and TruckBed plays them from there.

## Make your first qualities

1. Set `transcoding.prepared_dir` to a folder (in Server → Transcoding, under Advanced, "Qualities made ahead of time"), and restart the server.
2. Run `truckbed-server prepare <library folder>…`.
3. Play something. Server → Activity shows such a playback as "Prepared".

In Docker, run `prepare` in a one-off container with the server's image, settings and mounts. With [`docker/compose.yaml`](https://github.com/TruckBed/truckbed/blob/main/docker/compose.yaml), make the folder first (`mkdir docker/prepared`, owned by your `PUID`/`PGID`), and add one line to the service's `environment:` and one to its `volumes:`:

```yaml
    environment:
      # PUID and PGID stay
      TRUCKBED__TRANSCODING__PREPARED_DIR: /prepared
    volumes:
      # the other mounts stay
      - ./prepared:/prepared
```

Then restart the server with them and run `prepare`:

```sh
docker compose -f docker/compose.yaml up -d
docker compose -f docker/compose.yaml run --rm truckbed truckbed-server prepare /media/movies /media/shows
```

The demo server's [compose file](https://github.com/TruckBed/truckbed/blob/main/docker/demo/compose.yaml) goes further: a separate `prepare` service writes the folder, and the server mounts it read-only.

## The folder setting

`transcoding.prepared_dir`: a folder; empty by default.

A playback that finds a quality there serves it from the folder: no encoder runs for it, it takes none of the [conversions at once](Hardware-transcoding#conversions-at-once), and nothing in the folder is deleted. What isn't in the folder is converted while it plays, or refused where conversion is off; the log then names the folder the server looked for.

The server only reads the folder, so a read-only mount is fine. It is checked when you save it: it must be there and it must be possible to list it. Nothing is created or written. If the folder isn't there at startup (a disk that is away, a mount that is missing), the server starts without it, plays as it does with the setting empty, and the dashboard says so. Changes apply after a restart.

## Filling the folder

`truckbed-server prepare <library folder>…` makes, for every video under the folders, what the web player can ask for: each entry of its quality menu on each screen size, with each audio track, and with each image subtitle in the file drawn into the picture.

It makes one quality at a time and prints a line for each: made or already there, its size, and how long it took. What is there is left alone, so a run that was stopped is run again. It ends with status 1 if a quality couldn't be made.

- Run it with the settings file and the environment the server runs with, and from the same TruckBed build with the same ffmpeg. A quality is found under a name that says how it is made, and a server that would make it differently looks for another name.
- It reads the files, not the server's database, so the server can be running. It creates the folder if it isn't there, and works in a folder of its own in the cache folder.
- Run one `prepare` at a time: it removes what a stopped run left half made.

## Checking and cleaning up

- `prepare --check <library folder>…` lists what is missing and makes nothing. It ends with status 1 if anything is missing.
- `prepare --dry-run <library folder>…` lists every quality the folders need with the room it takes at most: its bitrate over the video's length. It makes and writes nothing.
- `prepare --prune <library folder>…` removes what the folder holds beyond that: what a stopped run left half made, qualities nothing asks for any more, and the qualities of files that are gone. It prints each path it removes.

With `--prune`, give every library folder: a file under none of them counts as gone. A folder that isn't there, holds no video or can't be read through is refused and nothing is removed, so a library that isn't mounted doesn't empty the folder.

## When a quality is out of date

A quality's name follows how it is made:

- the encoder and its settings (hardware acceleration, the software preset);
- its size and bitrate, and its sound;
- the subtitle drawn in;
- the video it is made from (size, codec, bit depth, frame rate);
- where its segments are cut.

After a change to one of them, or a TruckBed update that changes how qualities are made, the server looks for another name and no longer finds the old one: run `prepare` again, then `prepare --prune`.

A change to the tallest converted video, the number of qualities per playback, the remote bitrate limit or the local networks can ask for qualities that weren't needed before; `prepare --check` says so. A file that is replaced keeps its qualities only if its name and size stay the same, and then they show the old file.

## What can't be prepared

- A text subtitle drawn into the picture.
- A subtitle drawn in with its timing changed.
- Whatever an app asks that isn't on TruckBed's built-in list of requests, which covers the web player in Chromium, Firefox and Safari.

Where conversion is off these are refused, and the file plays as it is.

## How much room it takes

Every quality is the whole video again at its bitrate, and a file gets one for each size and bitrate the player can ask for, times its audio tracks and image subtitles: dozens for one file. `prepare --dry-run` says how much before anything is made.
