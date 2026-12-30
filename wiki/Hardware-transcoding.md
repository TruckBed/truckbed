Converting video ("transcoding") is needed when a device can't play a file as it is: an unsupported codec, too high a bitrate for the connection, or subtitles that must be drawn into the picture. A graphics card does this many times faster than the processor and uses far less power. This page shows how to hand TruckBed yours and what every conversion setting does.

## Give TruckBed your graphics card

Pass the card into the container. TruckBed's default, `auto`, then uses it.

**AMD or Intel:** add `--device /dev/dri` to `docker run`, or uncomment this in the compose file:

```yaml
    devices:
      - /dev/dri:/dev/dri
```

The image's entrypoint gives the server the groups that own the render nodes.

**NVIDIA:** install the [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html) on the host. Then add both of these to `docker run`; `--gpus all` alone doesn't give the container the video encoder:

```sh
--gpus all -e NVIDIA_DRIVER_CAPABILITIES=compute,video,utility
```

With Compose, add the [`docker/compose.nvidia.yaml`](https://github.com/TruckBed/truckbed/blob/main/docker/compose.nvidia.yaml) override, which sets the same and passes one card:

```sh
docker compose -f docker/compose.yaml -f docker/compose.nvidia.yaml up -d
```

Then open Server → Transcoding. It shows what was found, and why a card isn't used.

## Graphics card

`transcoding.hardware_acceleration`: `auto` (default), `none`, `vaapi` or `nvenc`.

- **auto** uses NVENC when an NVIDIA driver is there, otherwise VAAPI (AMD and Intel graphics on Linux), if a test conversion at startup works. Otherwise the processor.
- **vaapi** and **nvenc** insist on that one and log an error when it doesn't work.
- **none** always uses the processor.

If the card can't decode one file, the processor decodes it and the card still encodes; if that fails too, that playback continues on the processor. Server → Transcoding shows what was found and why a card isn't used.

In Docker, the card has to be [passed into the container](#give-truckbed-your-graphics-card). Intel QSV support isn't built yet *(planned)*.

With NVIDIA, the server tries each kind of video on the card at startup (a few seconds) to learn what it decodes; the rest is decoded on the processor and encoded on the card. Of several NVIDIA cards, the first is used. HDR video is tone-mapped on the card too (through OpenCL, which the Container Toolkit passes in with the card).

## Graphics card device

`transcoding.vaapi_device`: a render node such as `/dev/dri/renderD129`; empty by default.

Only AMD and Intel cards (VAAPI) use it. Empty, the server takes the first render node it finds (`/dev/dri/renderD*`, in name order); Server → Transcoding offers the ones it found.

- On a machine with several cards, `ls -l /dev/dri/by-path` shows which render node belongs to which card (by PCI address).
- In Docker, the node must be passed in (`--device /dev/dri`, or only that node).

With `hardware_acceleration` on `auto`, an NVIDIA card whose driver is present is tried first, and this setting only matters if it fails. To use an AMD or Intel card on a machine that also has an NVIDIA one, set `hardware_acceleration` to `vaapi`. Of several NVIDIA cards, the first is always used. Changes apply after a restart.

## Codecs on the graphics card

`transcoding.hardware_decode_off`: a list of codecs, by their ffprobe names (`h264`, `hevc`, `av1`, `vp9`, `vp8`, `mpeg2video`, `mpeg4`, `vc1`). Empty by default: the card decodes everything it can.

Server → Transcoding shows it as a group of switches, one per codec. A codec turned off is decoded by the processor, and the card still scales and encodes the video. Turn one off when the card's decoder misbehaves with it (corrupt pictures, failed conversions). A codec the card can't decode is listed off, with the reason; so is every codec while no card is in use.

Encoding has no switch: TruckBed converts video to H.264 only, so to keep it off the card, set the [graphics card](#graphics-card) to Processor only (`none`).

The setting stores what is turned off, so a new card or a codec a driver update adds starts on, and a config file moved to another machine keeps its choices for codecs this card can't do. A name TruckBed doesn't know is refused. Changes apply after a restart.

## Processor encoding speed

`transcoding.software_preset`: an x264 preset, default `veryfast`.

When the processor converts video, faster presets use less CPU but give a larger, softer picture at the same bitrate. `veryfast` keeps several 1080p streams realtime on a modern desktop processor. Go slower only if the processor has headroom: a conversion that can't keep up with playback stutters (the server then offers lower qualities first).

## Conversions at once

`transcoding.max_cpu_transcodes` and `transcoding.max_gpu_transcodes`: default 4 each, 0 to never convert. `transcoding.max_transcodes_per_user`: default 3, 0 for no limit.

A conversion is one video being converted, however many qualities of it are encoded. A video counts against the processor's cap or the graphics card's by the encoder it starts with; if the card fails on it and it carries on on the processor, it keeps the slot it started with. Playing a file as it is doesn't count, and a repackaged (remuxed) one only while a lower quality of it is played.

When every slot of a kind is taken, the next video of that kind is refused (the player says so and can try again), even when the other kind has room: TruckBed doesn't move a conversion the card would make onto the processor, which could slow every other one down. While a card is in use, all new conversions are the card's, so `max_cpu_transcodes` only matters without one, or at `0`. The per-person cap counts both kinds together.

`0` turns a kind off, for a machine that shouldn't convert video at all:

- That kind never converts. The other one doesn't step in: with a card in use and its cap at `0`, nothing is converted. To convert on the processor instead, turn the card off with `transcoding.hardware_acceleration`.
- A playback that needs a conversion is refused. When it was a change of quality, sound or subtitles, what was playing goes on.
- Playing a file as it is and repackaging one go on, also when its sound has to be converted. A repackaged file then has no lower qualities to switch to.
- With the processor's cap at `0`, a video the card fails on stops with an error instead of carrying on on the processor.

A paused playback keeps its conversion, though its encoder stops, so playing on never waits for a free one. A repackaged file played in a lower quality keeps its conversion the same way, and gives it back about half a minute after the player is on the repackaged quality again.

`playback.paused_timeout_minutes` (default 0, no limit) ends playbacks paused for longer; the viewer is told why and can carry on. Nothing else ends a paused playback while its player is open. When the player has gone (a crashed browser, a lost connection), the playback ends by itself after about five minutes and its conversion is free again.

Changes to the caps apply after a restart.

## Qualities per playback

`transcoding.abr_renditions`: 1–5, default 4.

Each playback that needs converting offers a ladder of qualities: the best one this device can show on top, then 1080p, 720p, 480p and 360p below it. The player steps down when the connection or the converter can't keep up, and back up when it can. Only the quality a player is actually using gets converted, so a longer ladder costs nothing until it's used. `1` turns switching off: one quality per playback.

## Conversion folder

`transcoding.transcode_dir`: a folder; empty by default, which is `transcodes` in the cache folder (`/cache/transcodes` in the container image).

Every playback that is converted or repackaged writes its video here, in a folder of its own (`session-…`), while it plays. That folder is deleted when the playback ends:

- when the player ends it (as it closes, or once the title has played to its end);
- when an admin stops it;
- when it was [paused for too long](#conversions-at-once);
- or when its player has gone.

The server takes a player for gone after five minutes without a request; a paused one asks for nothing, so it must also have stopped reporting for 90 seconds. At startup the server deletes the `session-…` folders a previous run left behind; nothing else in the folder is touched. An empty `truckbed.lock` in it shows other TruckBed servers that the folder is taken.

The folder is checked when you save it: it must be possible to create it and write to it, and no other running TruckBed server may be using it. If it can't be used at startup (a disk that is gone, a hand-edited `truckbed.toml`, another server that has it), the server starts with the default folder and the dashboard says so.

How much space it needs: a playback keeps the video from 3 minutes behind the player to 90 seconds ahead of it, where the encoder pauses, and deletes the rest as it goes. That is about 4.5 minutes of video however long it plays, at the bitrate of each quality being made:

| Quality | Bitrate, at most about | Space per playback |
|---|---|---|
| Converted to 720p | 4 Mbit/s | 135 MB |
| Converted to 1080p | 8 Mbit/s | 270 MB |
| Converted to 4K | 20 Mbit/s | 675 MB |
| Repackaged, for example a 40 Mbit/s 4K file | its own | 1.35 GB |

For a few minutes after a change of quality, a playback holds both. Skipping back further than what is kept makes that part again, as skipping ahead does.

Multiply by the playbacks you expect at once, up to the [conversion limits](#conversions-at-once), and leave some room: the 4 GB in [`docker/compose.yaml`](https://github.com/TruckBed/truckbed/blob/main/docker/compose.yaml) hold about 14 conversions to 1080p, five to 4K, or two 40 Mbit/s repackaged files.

A fast SSD is a good place for it. A RAM disk (tmpfs) is faster still and spares the SSD, but it has to be big enough: when the folder is full, the conversions writing to it fail. Changes apply after a restart.
