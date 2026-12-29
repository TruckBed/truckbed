Back up the config folder (`/config` in the container). An upgrade copies the database before it changes it, but that copy is no substitute for a backup.

## What to back up

Everything the server can't make again is in the config folder and the data folder: `truckbed.toml`, the database (`truckbed.db`: accounts, libraries, watch history, playlists), `metadata/`, `branding/` and `plugins/`. In the container both are `/config`, the one volume. Without it they are the folders the server names in the first line of its log. The cache folder and your media don't belong in it.

A backup holds password hashes and saved passwords, so keep it as private as the server.

**Export settings** in the dashboard (Server → About, under "Back up settings") only exports changed settings, and only those your role holds: it has no accounts or watch history.

## Back up with the server stopped

Copy the whole folder:

```sh
docker stop truckbed
cp -a config config-backup
docker start truckbed
```

## Back up with the server running

Don't copy `truckbed.db` itself: the latest changes are in `truckbed.db-wal`, and a copy of the two can be torn. Let SQLite make the copy (the `sqlite3` program on the host, as the user the server runs as), then copy the other files as they are:

```sh
sqlite3 config/truckbed.db "VACUUM INTO 'truckbed-backup.db'"
```

## Restore a backup

1. Stop the server.
2. Put the folder back with the same owner (`PUID`/`PGID`). A `truckbed-backup.db` goes back as `truckbed.db`; delete `truckbed.db-wal` and `truckbed.db-shm` when you put it there.
3. Start the same version of TruckBed or a newer one.

## Upgrade

A new version may have to change the database. It does that when it starts, and it copies the database first, to `truckbed.db.schema-<number>` beside it (the number is the version of the database's layout). The server answers once both are done; the log says when the copy starts, its size and how long it took.

- **Space:** the copy is about as big as `truckbed.db`, and the change itself can need as much again for a moment. Have twice the size of `truckbed.db` free.
- **If the copy fails** (a full disk, a folder that can't be written), the server doesn't start, the log says why, and the database is as it was. Fix that and start it again.
- **The three newest copies are kept.** You can delete them once you're happy with the new version. They are no replacement for a backup: they are on the same disk and hold only the database.

## Go back after a failed upgrade

1. Stop the server.
2. In the data folder (`/config` in the container), move `truckbed.db`, `truckbed.db-wal` and `truckbed.db-shm` somewhere else.
3. Rename the `truckbed.db.schema-<number>` the upgrade made to `truckbed.db`. If it made several (it started more than once), take the one with the lowest number: the others hold a database that was changed halfway.
4. Start the version of TruckBed you had before. The newer one would upgrade the copy again, and an older one doesn't start with a database a newer one has changed.

What happened after the upgrade (watched titles, new accounts) isn't in the copy. Settings only the newer version has are [ignored](Configuration#settings-truckbed-doesnt-know) by the older one.

## Shutdown grace period

`server.shutdown_grace_secs`: default 5. Applies after a restart.

When the server is asked to stop, it tells everyone watching and gives open connections this long to finish; a video that is being sent can use all of it. Then it writes the last of the watch history and the metrics, waits up to 3 seconds for notifications that are being sent, and closes the database. If it is killed before that, the end of what was playing is missing from the history (the database itself survives it).

Docker kills a container 10 seconds after asking it to stop, unless you give it longer. [`docker/compose.yaml`](https://github.com/TruckBed/truckbed/blob/main/docker/compose.yaml) sets 30 seconds (`stop_grace_period: 30s`); with `docker run`, add `--stop-timeout 30`. If you raise the grace period, keep that time at least 10 seconds above it.
