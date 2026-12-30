TruckBed works with nothing configured. When you want something different, change it in the dashboard: that is all most servers need. The same settings can also be set in a file or with environment variables.

## Change a setting in the dashboard

Open **Server** and pick a page. Each setting has a one-line explanation and its default, says when it needs a restart, and can be reset. The search box finds a setting on any page, and "Learn more" opens the longer story in this wiki.

## Where settings come from, and which wins

A setting can be set in three places. Where nothing sets it, the built-in default applies.

| Place | What it is | Wins over |
|---|---|---|
| Dashboard | Saves to `truckbed.toml` | the default |
| `<config dir>/truckbed.toml` | The same file, edited by hand | the default |
| `TRUCKBED__<SECTION>__<KEY>` | An environment variable | the file and the dashboard |

The dashboard shows a setting that an environment variable sets as read-only. Saving from the dashboard keeps the file's other settings and your comments.

## The settings file

In the container the file is `/config/truckbed.toml`. The server reads it when it starts, so restart after editing it by hand.

```toml
[server]
name = "Living Room"
public_url = "https://media.example.com"   # needed for links in emails

[library]
scan_interval_minutes = 360   # periodic rescan; NFS/SMB shares don't report changes

[metadata]
tmdb_api_key = "..."          # optional: your own v3 key or v4 read-access token
language = "en-US"

[transcoding]
hardware_acceleration = "auto"   # auto | none | vaapi | nvenc
```

The config dir can be chosen with `TRUCKBED_CONFIG_DIR`; the image sets it to `/config`. `TRUCKBED_DATA_DIR` and `TRUCKBED_CACHE_DIR` do the same for the data and cache folders.

## Environment variables

The name is `TRUCKBED__<SECTION>__<KEY>`, e.g. `TRUCKBED__TRANSCODING__MAX_HEIGHT=1080`.

- A text setting takes the value as it is, also when it's only digits (`12345678`).
- In a plugin's text setting, a value in brackets needs quotes around it (`"[a]"`), or it is read as a list.
- A list goes in brackets (`[10.0.0.0/8, 192.168.0.0/16]`).
- A plugin's setting is `TRUCKBED__PLUGIN__<ID>__<KEY>` ([Plugins](Plugins#settings)).

In Compose they go under `environment:`:

```yaml
    environment:
      TRUCKBED__LOGGING__FORMAT: json
```

The image itself sets `TRUCKBED__SERVER__BIND`, so in Docker the [listen address](Network-and-remote-access#listen-address) is read-only in the dashboard.

## See every setting

- `truckbed-server settings` prints the values in effect after the file and the environment, with passwords and keys hidden. In Docker: `docker exec truckbed truckbed-server settings`.
- [`settings.schema.json`](https://github.com/TruckBed/truckbed/blob/main/settings.schema.json) is the full list: every setting with its default.

## Who sees which settings

The dashboard shows an account only the settings its role holds. Server → Roles gives them out in twelve areas (Server, Sign-in, Email, Library, Metadata, Transcoding, Playback, Plugins, Metrics, Logs, Notifications, Appearance) and marks the four that reach further than their own settings. The built-in Admin role holds all of them.

## Settings TruckBed doesn't know

A key in `truckbed.toml`, or a `TRUCKBED__<SECTION>__<KEY>` variable, may name a setting that doesn't exist: it is mistyped, or another version of TruckBed has it. The server starts without it. The log and the dashboard's list of server problems name it and the file or variable it comes from.

- **In the file:** the next save of that section in the dashboard removes it, or remove the line yourself.
- **In the environment:** correct or remove the variable.
- The list of problems is made at startup, so the entry goes with the next restart.

A settings file with such a key can't be imported: the import names the key and changes nothing.

A value that a setting can't take is different. In the file or the environment, a wrong type or a number out of range is an error that names the setting, and the server doesn't start. A bad [log level](Monitoring-and-notifications#log-detail) or [conversion folder](Hardware-transcoding#conversion-folder) falls back to the default instead.

## A broken settings file

When `truckbed.toml` can't be read while the server runs, the dashboard's list of server problems names the file and, when it's known, where it is broken. Settings can't be shown or saved until it's corrected, and the server won't start with it.
