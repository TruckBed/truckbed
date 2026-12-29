Add your folders in Server → Libraries; in Docker, use the paths inside the container (e.g. `/media/movies`). TruckBed scans them, fills in titles and artwork, and picks up new files. This page covers where that information comes from and the settings behind it.

## Where titles and artwork come from

Local `.nfo` files and artwork next to your media always win; [TMDB](https://www.themoviedb.org/) fills in the rest, using the key TruckBed ships with. You can set [your own key](#your-tmdb-api-key). Turn TMDB off (`metadata.tmdb_enabled`, "Fetch details from TMDB") to use local files only.

`.nfo` files are Kodi-style:

| For | File |
|---|---|
| A movie | `<name>.nfo`, or `movie.nfo` in a folder of its own |
| A series | `tvshow.nfo` |
| A season | `season.nfo` |
| An episode | `<name>.nfo` |

`<name>` is the video file's name without its extension. Artwork can be `jpg`, `jpeg`, `png` or `webp`, and names are matched in any letter case:

| Picture | Next to the file | In a title's own folder |
|---|---|---|
| Poster | `<name>-poster`, `<name>` | `poster`, `folder`, `cover`, `movie`, `show` |
| Backdrop | `<name>-fanart`, `<name>-backdrop` | `fanart`, `backdrop`, `background`, `art` |
| Logo | `<name>-logo`, `<name>-clearlogo` | `logo`, `clearlogo` |
| Thumbnail | `<name>-landscape`, `<name>-thumb` | `landscape`, `thumb` |

- The names in the last column count only when the folder holds that one title, or is a series' folder.
- An episode's picture is `<name>-thumb`, `<name>` or `<name>-screenshot`.
- A season's poster is `poster`, `folder` or `cover` in the season's folder, or `season01-poster`, `season1-poster` or `season01` in the series folder (`season-specials-poster` for specials).

## Watch folders for changes

`library.watch_files`: default on. `library.scan_interval_minutes`: default 360, at most 525600 (a year), 0 for no periodic scans. `library.scan_on_start`: default off. All three apply after a restart.

With watching on, the server asks the operating system to report changes in every library folder (inotify) and scans a library 15 seconds after the last change in it, so copying a whole season starts one scan. Setting the watches up walks every folder of every library; it runs in the background after startup, so on a big library new files are noticed only once it has finished.

Each folder takes one inotify watch, and the kernel limits how many a user may have (`/proc/sys/fs/inotify/max_user_watches`): a folder that can't be watched is named in the log, and only the periodic scan picks up its changes.

**Network shares** (NFS, SMB/CIFS) usually report only changes made by the machine TruckBed runs on, not those made on the file server or by other machines. Libraries on a share rely on the periodic scan, which rescans every library every `scan_interval_minutes`: lower it if new files on a share should show up sooner. A scan reads the folders, not the files, so it is cheap on a library that hasn't changed.

**Changes while the server was stopped** aren't reported by watching: they wait for the next periodic scan, or for someone to start one. With `scan_on_start` on, the server scans every library each time it starts. It is for a server whose folders change while it is stopped, or one that neither watches them nor scans on a timer.

The startup scans run in the background and don't hold up the start. They are queued before the server answers its first request, so a script that starts it can wait for them: `GET /api/v1/libraries/activity` shows them in `queued` or `running` until they are over.

## Index for fast seeking

`library.extract_keyframes`: default on.

As the second part of the full library index (Server → Activity, where it can be paused), the server reads each video once in the background to note where its keyframes are. With that index it can repackage a file without converting it and still let players seek anywhere and switch quality cleanly. Turning it off saves that one read per file (useful on very slow network shares); such files are converted instead when repackaging would be needed.

## Your TMDB API key

`metadata.tmdb_api_key`: empty by default.

TruckBed ships with its own key for The Movie Database, so metadata works out of the box. If you have your own (free at themoviedb.org → Settings → API), set it here and it's used instead: the v3 "API key" or the v4 "API read access token" works. The key is never shown again or included in settings exports.

## Metadata settings and existing titles

Fetch details from TMDB, Metadata language and Download artwork are used whenever TruckBed looks a title up. New titles get the new settings straight away; titles already in your libraries keep the details they were given until their metadata is refreshed.

After you change one of these (and restart), the dashboard offers **Refresh all metadata**, which rescans every library and looks every title up again. On a big library that takes a while: it runs in the background and Activity shows its progress. It also analyzes the files again that ffprobe refused before.
