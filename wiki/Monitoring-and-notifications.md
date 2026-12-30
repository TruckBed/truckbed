Server → Activity shows what is playing and how busy the server is, Server → Logs shows the log, and Server → Notifications tells you when something happens.

## Log detail

`logging.level`: default `info`.

One of `error`, `warn`, `info`, `debug` or `trace`, from quietest to noisiest. It can also be set per part of the server, e.g. `info,truckbed_transcode=debug` logs the ffmpeg command lines of each conversion. The `RUST_LOG` environment variable, when set, wins. Server → Logs shows the recent log live.

A word on its own has to be a level; a part of the server always comes with one (`truckbed_api=debug`). A value that can't be read as a filter, a misspelled level included, is refused when you save it. One that got into `truckbed.toml` another way doesn't stop the server: it starts with `info`, and the dashboard says so. Changes apply after a restart.

To see why a playback got the quality it did, set `info,truckbed_transcode=debug,truckbed_api=debug` and play it again:

- **`truckbed_transcode`** logs each conversion's ffmpeg command line, when a conversion is paused for being far enough ahead of the player (`throttling encoder`: it is fast enough) and when one stops because the player moved to another quality.
- **`truckbed_api`** logs every progress report (`progress report`, about one in ten seconds per playback) with `bandwidth_bps`: how fast the player judges its own connection to be, which is what Auto picks a quality by. The web player shows the same number in Playback information, as Connection speed. A player that measures none sends none.

## System metrics

`metrics.enabled`: default on. `metrics.retention_days`: default 30 (1–365). Both apply after a restart.

The server measures its processor, memory, graphics card and network use every 10 seconds for the graphs on Server → Activity, under Metrics. What it measures is what its environment shows it:

- **Processor and memory:** in a container, the container's own share (its cgroup), and the memory total is the container's limit when one is set (`--memory`, `mem_limit`), otherwise the machine's memory.
- **Without a container** it is the whole machine. Either way, page cache the kernel can drop at once doesn't count as used.
- **Graphics card:** the card transcoding uses when there is one. AMD cards are read from the kernel's files for the card (`gpu_busy_percent`, `mem_info_vram_used`), so in Docker the `--device /dev/dri` that transcoding needs is enough.
- **NVIDIA cards** are read through NVML, the driver's management library, which the NVIDIA Container Toolkit passes in [with the card](Hardware-transcoding#give-truckbed-your-graphics-card); without it the page says the card's use can't be read.
- **Intel cards** aren't measured yet *(planned)*.
- **Network:** the bytes the server itself sends and receives over HTTP (video, pictures, pages, uploads), as they go over the network (compressed where they are compressed). Other programs on the machine, and the network card's own counters, don't count.

Samples wait in memory and are written to the database about once a minute and when the server stops. Samples older than a day are averaged into 5-minute points, and points older than `retention_days` are deleted, so 30 days take a few megabytes. Turning recording off keeps what was recorded until it is older than the retention.

## Notification webhooks

Server → Notifications sends to Discord, ntfy, Telegram, email or a webhook. A **webhook** destination gets a JSON `POST` for each notification:

```json
{
  "type": "playback_started",
  "title": "Sam started watching",
  "text": "Alien (1979) on Living room (web) · direct play",
  "time": 1765000000000,
  "fields": {
    "sessionId": "9f1c…",
    "userId": 3,
    "itemId": 42,
    "mode": "direct",
    "device": "Living room",
    "client": "web",
    "address": "192.168.1.20"
  }
}
```

- `type`: what happened: `playback_started`, `playback_stopped`, `titles_added`, `sign_up`, `invite_used`, `sign_in_lockout`, `scan_failed`, `transcode_failed`, `plugin_stopped`, or `test` from the Send test button.
- `title` and `text`: the notification in words, as the other kinds show it.
- `time`: when it happened, in Unix milliseconds.
- `fields`: the server event's own fields, as [plugins get them](https://github.com/TruckBed/truckbed/blob/main/docs/plugins.md#events) (`titles_added` is a scan's `library_scan_finished`, plus `itemIds`, the titles it added). New fields can appear; ignore what you don't know.

Any answer from 200 to 299 counts as delivered. The URL may be on your own network. A `307` or `308` redirect is followed. Any other redirect would lose the notification on the way, so it counts as a failure that names where the service moved: enter the new address.

## How notifications are delivered

This holds for every kind of destination:

- Nothing waits for a notification: they queue (at most 256; when full, the oldest goes) and are sent in the background, one at a time per destination.
- A network error, a `429` (its `Retry-After` honored, up to a minute) or a `5xx` is tried again after 2, 10 and 30 seconds. Any other answer is final.
- An email is tried again when the mail server doesn't answer or refuses for now. A refusal for good, such as a wrong password, isn't: repeated failed sign-ins can lock a mail account.
- The same title and text go to a destination at most once in 5 minutes, so a sign-in attack or a flapping folder doesn't flood it.
- A notification that couldn't be delivered shows on the problems list until one is delivered, or the destination is changed, turned off or deleted. The service's answer is shown without the destination's secret (its URL or token).
