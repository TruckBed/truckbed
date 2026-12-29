# Settings: the details

The dashboard (Server → each page) explains every setting in one line. This page has the
longer story for the technical ones; their "Learn more" links land here. (The dashboard links
to these headings by name, so a heading can't be renamed without changing the setting's
`x-docs` link in the Rust source.)

Every setting can also be set in `truckbed.toml` (in the config folder) or with an environment
variable, `TRUCKBED__<SECTION>__<KEY>`, e.g. `TRUCKBED__TRANSCODING__MAX_HEIGHT=1080`.
Environment variables win over the file, and the dashboard shows those settings read-only.
A text setting takes the value as it is, also when it's only digits (`12345678`); a list goes
in brackets (`[10.0.0.0/8, 192.168.0.0/16]`).
`settings.schema.json` in the repository lists every setting with its default.

The dashboard shows an account only the settings its role holds. Server → Roles gives them out
in twelve areas (Server, Sign-in, Email, Library, Metadata, Transcoding, Playback, Plugins,
Metrics, Logs, Notifications, Appearance) and marks the four that reach further than their own
settings. The built-in Admin role holds all of them.

### Settings TruckBed doesn't know

A key in `truckbed.toml`, or a `TRUCKBED__<SECTION>__<KEY>` variable, may name a setting that
doesn't exist: it is mistyped, or another version of TruckBed has it. The server starts without
it. The log and the dashboard's list of server problems name it and the file or variable it
comes from.

- **In the file:** the next save of that section in the dashboard removes it, or remove the
  line yourself.
- **In the environment:** correct or remove the variable.
- The list of problems is made at startup, so the entry goes with the next restart.

A settings file with such a key can't be imported: the import names the key and changes nothing.

## Graphics card

`transcoding.hardware_acceleration`: `auto` (default), `none`, `vaapi` or `nvenc`.

Converting video ("transcoding") is needed when a device can't play a file as it is: an
unsupported codec, too high a bitrate for the connection, or subtitles that must be drawn
into the picture. A graphics card does this many times faster than the processor and uses
far less power.

- **auto** uses NVENC when an NVIDIA driver is there, otherwise VAAPI (AMD and Intel graphics
  on Linux), if a test conversion at startup works. Otherwise the processor.
- **vaapi** and **nvenc** insist on that one and log an error when it doesn't work.
- **none** always uses the processor.

If the card can't decode one file, the processor decodes it and the card still encodes; if
that fails too, that playback continues on the processor. Server → Transcoding
shows what was found and why a card isn't used.

In Docker, pass an AMD or Intel card in with `--device /dev/dri`; the image's entrypoint gives
the server the groups that own the render nodes. An NVIDIA card needs the NVIDIA Container
Toolkit on the host and `--gpus all` (or `docker/compose.nvidia.yaml`). Intel QSV support is
planned.

With NVIDIA, the server tries each kind of video on the card at startup (a few seconds) to
learn what it decodes; the rest is decoded on the processor and encoded on the card. Of
several NVIDIA cards, the first is used. HDR video is tone-mapped on the card too (through
OpenCL, which the Container Toolkit passes in with the card).

## Graphics card device

`transcoding.vaapi_device`: a render node such as `/dev/dri/renderD129`; empty by default.

Only AMD and Intel cards (VAAPI) use it. Empty, the server takes the first render node it
finds (`/dev/dri/renderD*`, in name order); Server → Transcoding offers the ones it found. On a
machine with several cards, `ls -l /dev/dri/by-path` shows which render node belongs to which
card (by PCI address). In Docker, the node must be passed in (`--device /dev/dri`, or only
that node).

With `hardware_acceleration` on `auto`, an NVIDIA card whose driver is present is tried first,
and this setting only matters if it fails. To use an AMD or Intel card on a machine that also
has an NVIDIA one, set `hardware_acceleration` to `vaapi`. Of several NVIDIA cards, the first
is always used. Changes apply after a restart.

## Codecs on the graphics card

`transcoding.hardware_decode_off`: a list of codecs, by their ffprobe names (`h264`, `hevc`,
`av1`, `vp9`, `vp8`, `mpeg2video`, `mpeg4`, `vc1`). Empty by default: the card decodes
everything it can.

Server → Transcoding shows it as a group of switches, one per codec. A codec turned off is
decoded by the processor, and the card still scales and encodes the video. Turn one off when
the card's decoder misbehaves with it (corrupt pictures, failed conversions). A codec the card
can't decode is listed off, with the reason; so is every codec while no card is in use.

Encoding has no switch: TruckBed converts video to H.264 only, so to keep it off the card, set
the [graphics card](#graphics-card) to Processor only (`none`).

The setting stores what is turned off, so a new card or a codec a driver update adds starts
on, and a config file moved to another machine keeps its choices for codecs this card can't
do. A name TruckBed doesn't know is refused. Changes apply after a restart.

## Processor encoding speed

`transcoding.software_preset`: an x264 preset, default `veryfast`.

When the processor converts video, faster presets use less CPU but give a larger, softer
picture at the same bitrate. `veryfast` keeps several 1080p streams realtime on a modern
desktop processor. Go slower only if the processor has headroom: a conversion that can't keep
up with playback stutters (the server then offers lower qualities first).

## Conversions at once

`transcoding.max_cpu_transcodes` and `transcoding.max_gpu_transcodes`: default 4 each, 0 to
never convert. `transcoding.max_transcodes_per_user`: default 3, 0 for no limit.

A conversion is one video being converted, however many qualities of it are encoded. A video
counts against the processor's cap or the graphics card's by the encoder it starts with; if
the card fails on it and it carries on on the processor, it keeps the slot it started with.
Playing a file as it is doesn't count, and a repackaged (remuxed) one only while a lower
quality of it is played.

When every slot of a kind is taken, the next video of that kind is refused (the player says
so and can try again), even when the other kind has room: TruckBed doesn't move a conversion
the card would make onto the processor, which could slow every other one down. While a card
is in use, all new conversions are the card's, so `max_cpu_transcodes` only matters without
one, or at `0`. The per-person cap counts both kinds together.

`0` turns a kind off, for a machine that shouldn't convert video at all:

- That kind never converts. The other one doesn't step in: with a card in use and its cap at
  `0`, nothing is converted. To convert on the processor instead, turn the card off with
  `transcoding.hardware_acceleration`.
- A playback that needs a conversion is refused. When it was a change of quality, sound or
  subtitles, what was playing goes on.
- Playing a file as it is and repackaging one go on, also when its sound has to be converted.
  A repackaged file then has no lower qualities to switch to.
- With the processor's cap at `0`, a video the card fails on stops with an error instead of
  carrying on on the processor.

A paused playback keeps its conversion, though its encoder stops, so playing on never waits
for a free one. A repackaged file played in a lower quality keeps its conversion the same
way, and gives it back about half a minute after the player is on the repackaged quality again.
`playback.paused_timeout_minutes` (default 0, no limit) ends playbacks paused for longer; the
viewer is told why and can carry on. Nothing else ends a paused playback while its player is
open. When the player has gone (a crashed browser, a lost connection), the playback ends by
itself after about five minutes and its conversion is free again.

Changes to the caps apply after a restart.

## Qualities per playback

`transcoding.abr_renditions`: 1–5, default 4.

Each playback that needs converting offers a ladder of qualities: the best one this device can
show on top, then 1080p, 720p, 480p and 360p below it. The player steps down when the
connection or the converter can't keep up, and back up when it can. Only the quality a player
is actually using gets converted, so a longer ladder costs nothing until it's used.
`1` turns switching off: one quality per playback.

## Conversion folder

`transcoding.transcode_dir`: a folder; empty by default, which is `transcodes` in the cache
folder (`/cache/transcodes` in the container image).

Every playback that is converted or repackaged writes its video here, in a folder of its own
(`session-…`), while it plays. That folder is deleted when the playback ends: when the player
ends it (as it closes, or once the title has played to its end), when an admin stops it, when
it was [paused for too long](#conversions-at-once), or when its player has gone. The server takes a player for gone after five minutes without a request; a
paused one asks for nothing, so it must also have stopped reporting for 90 seconds. At startup
the server deletes the `session-…` folders a previous run left behind; nothing else in the
folder is touched.

The folder is checked when you save it: it must be possible to create it and write to it. If
it can't be used at startup (a disk that is gone, a hand-edited `truckbed.toml`), the server
starts with the default folder and the dashboard says so.

How much space it needs: a playback keeps the video from 3 minutes behind the player to 90
seconds ahead of it, where the encoder pauses, and deletes the rest as it goes. That is about
4.5 minutes of video however long it plays, at the bitrate of each quality being made:

| Quality | Bitrate, at most about | Space per playback |
|---|---|---|
| Converted to 720p | 4 Mbit/s | 135 MB |
| Converted to 1080p | 8 Mbit/s | 270 MB |
| Converted to 4K | 20 Mbit/s | 675 MB |
| Repackaged, for example a 40 Mbit/s 4K file | its own | 1.35 GB |

For a few minutes after a change of quality, a playback holds both. Skipping back further than
what is kept makes that part again, as skipping ahead does. Multiply by the playbacks you
expect at once, up to the [conversion limits](#conversions-at-once), and leave some room: the
4 GB in `docker/compose.yaml` hold about 14 conversions to 1080p, five to 4K, or two 40 Mbit/s
repackaged files. On Windows the encoder can't be paused, so a playback there can hold
everything from 3 minutes behind the player to the end of the video.

A fast SSD is a good place for it. A RAM disk (tmpfs) is faster still and spares the SSD, but
it has to be big enough: when the folder is full, the conversions writing to it fail. Changes
apply after a restart.

## Qualities made ahead of time

`transcoding.prepared_dir`: a folder; empty by default.

A folder of finished qualities, for a machine that can't convert video as fast as it plays.
A playback that finds a quality there serves it from the folder: no encoder runs for it, it
takes none of the [conversions at once](#conversions-at-once), and nothing in the folder is
deleted. Activity shows such a playback as "Prepared". What isn't in the folder is
converted while it plays, or refused where conversion is off; the log then names the folder
the server looked for.

The server only reads the folder, so a read-only mount is fine. It is checked when you save
it: it must be there and it must be possible to list it. Nothing is created or written. If the
folder isn't there at startup (a disk that is away, a mount that is missing), the server starts
without it, plays as it does with the setting empty, and the dashboard says so. Changes apply
after a restart.

**Filling it.** `truckbed-server prepare <library folder>…` makes, for every video under the
folders, what the web player can ask for: each entry of its quality menu on each screen size,
with each audio track, and with each image subtitle in the file drawn into the picture. It
makes one quality at a time and prints a line for each: made or already there, its size, and
how long it took. What is there is left alone, so a run that was stopped is run again. It ends
with status 1 if a quality couldn't be made.

- Run it with the settings file and the environment the server runs with, and from the same
  TruckBed build with the same ffmpeg. A quality is found under a name that says how it is
  made, and a server that would make it differently looks for another name.
- It reads the files, not the server's database, so the server can be running. It creates the
  folder if it isn't there, and works in a folder of its own in the cache folder.
- Run one `prepare` at a time: it removes what a stopped run left half made.

**Asking first, and cleaning up:**

- `prepare --check <library folder>…` lists what is missing and makes nothing. It ends with
  status 1 if anything is missing.
- `prepare --dry-run <library folder>…` lists every quality the folders need with the room it
  takes at most: its bitrate over the video's length. It makes and writes nothing.
- `prepare --prune <library folder>…` removes what the folder holds beyond that: what a stopped
  run left half made, qualities nothing asks for any more, and the qualities of files that
  are gone. It prints each path it removes. Give every library folder: a file under none of
  them counts as gone. A folder that isn't there, holds no video or can't be read through
  is refused and nothing is removed, so a library that isn't mounted doesn't empty the folder.

**When a quality is out of date.** Its name follows how it is made: the encoder and its
settings (hardware acceleration, the software preset), its size and bitrate, its sound, the
subtitle drawn in, the video it is made from (size, codec, bit depth, frame rate) and where its
segments are cut. After a change to one of them, or a TruckBed update that changes how
qualities are made, the server looks for another name and no longer finds the old one: run
`prepare` again, then `prepare --prune`. A change to the tallest converted video, the number
of qualities per playback, the remote bitrate limit or the local networks can ask for
qualities that weren't needed before; `prepare --check` says so. A file that is replaced
keeps its qualities only if its name and size stay the same, and then they show the old file.

**What can't be prepared.** A text subtitle drawn into the picture, a subtitle drawn in with
its timing changed, and whatever a client asks that the list of requests doesn't hold
(`crates/server/src/prepare-shapes.json`: the web player in Chromium, Firefox and Safari). Where
conversion is off these are refused, and the file plays as it is.

**Room.** Every quality is the whole video again at its bitrate, and a file gets one for each
size and bitrate the player can ask for, times its audio tracks and image subtitles: dozens
for one file. `prepare --dry-run` says how much before anything is made.

## Index for fast seeking

`library.extract_keyframes`: default on.

As the second part of the full library index (Server → Activity, where it can be paused), the
server reads each video once in the background to note where its keyframes are. With that index it can repackage a file without converting it and still let players seek
anywhere and switch quality cleanly. Turning it off saves that one read per file (useful on
very slow network shares); such files are converted instead when repackaging would be needed.

## Watch folders for changes

`library.watch_files`: default on. `library.scan_interval_minutes`: default 360, at most
525600 (a year), 0 for no periodic scans. `library.scan_on_start`: default off. All three apply
after a restart.

With watching on, the server asks the operating system to report changes in every library
folder (inotify on Linux, change notifications on Windows) and scans a library 15 seconds
after the last change in it, so copying a whole season starts one scan. Setting the watches
up walks every folder of every library; it runs in the background after startup, so on a big
library new files are noticed only once it has finished. On Linux each folder takes one
inotify watch, and the kernel limits how many a user may have
(`/proc/sys/fs/inotify/max_user_watches`): a folder that can't be watched is named in the
log, and only the periodic scan picks up its changes.

Network shares (NFS, SMB/CIFS) usually report only changes made by the machine TruckBed runs
on, not those made on the file server or by other machines. Libraries on a share rely on the
periodic scan, which rescans every library every `scan_interval_minutes`: lower it if new files
on a share should show up sooner. A scan reads the folders, not the files, so it is cheap on a
library that hasn't changed.

Watching reports nothing that changed while the server was stopped: that waits for the next
periodic scan, or for someone to start one. With `scan_on_start` on, the server scans every
library each time it starts. It is for a server whose folders change while it is stopped, or one
that neither watches them nor scans on a timer. The scans run in the background and don't hold
up the start. They are queued before the server answers its first request, so a script that
starts it can wait for them: `GET /api/v1/libraries/activity` shows them in `queued` or `running`
until they are over.

## Your TMDB API key

`metadata.tmdb_api_key`: empty by default.

TruckBed ships with its own key for The Movie Database, so metadata works out of the box. If
you have your own (free at themoviedb.org → Settings → API), set it here and it's used
instead: the v3 "API key" or the v4 "API read access token" works. The key is never shown
again or included in settings exports.

## Metadata settings and existing titles

Fetch details from TMDB, Metadata language and Download artwork are used whenever TruckBed looks
a title up. New titles get the new settings straight away; titles already in your libraries
keep the details they were given until their metadata is refreshed. After you change one of
these (and restart), the dashboard offers **Refresh all metadata**, which rescans every library
and looks every title up again. On a big library that takes a while: it runs in the background
and Activity shows its progress. It also analyzes the files again that ffprobe refused before.

## Listen address

`server.bind`: default `0.0.0.0:8420`.

`0.0.0.0` listens on every IPv4 network the machine has; `[::]` listens on IPv6 (and IPv4 too
on most Linux systems); `127.0.0.1` only accepts connections from the same machine (useful
behind a reverse proxy on the same host). Changing it needs a restart, and after that the
dashboard is at the new address.

## HTTPS-only sign-in cookie

`auth.secure_cookies`: default off.

Browsers sign in with a cookie. Turn this on when TruckBed is reached over HTTPS, usually
through a reverse proxy (Caddy, nginx, Traefik) that handles the certificate: the browser
then never sends the cookie over plain HTTP. Leave it off if you also reach the server over
plain `http://` on your network, or sign-in won't stick there.

## Public address

`server.public_url`: default empty.

The address people use to reach TruckBed, as they'd type it in a browser, e.g.
`https://media.example.com`. Links in emails (password resets, address confirmations,
invitations) point here, so those emails can't be sent without it. TruckBed doesn't take the
address from incoming requests for this: a forged `Host` header could otherwise make it email
a reset link to someone else's site.

## Trusted proxies

`server.trusted_proxies`: default this machine only (`127.0.0.0/8`, `::1`).

Behind a reverse proxy every request seems to come from the proxy. Requests from these
addresses may say who the real client is in an `X-Forwarded-For` header; from anywhere else
the header is ignored, so nobody can pretend to be someone else to get around sign-in
throttling. An empty list ignores the header altogether.

A proxy that runs on the same machine as TruckBed, outside containers, works without changes.
Any other proxy has to be added, or everyone behind it shares one throttle and a few wrong
passwords from one person lock the others out for a minute:

- **A proxy in a container** (Caddy, Traefik, nginx next to TruckBed in Compose): add the
  network the two share, e.g. `172.18.0.0/16` (`docker network inspect <network>` shows it),
  or give the proxy a fixed address and add only that.
- **A proxy on another machine:** add its address, e.g. `192.168.1.5`.

List only addresses you control. Every address in the list can claim to be any client.

```toml
[server]
trusted_proxies = ["127.0.0.0/8", "::1", "172.18.0.0/16"]
```

The proxy must set `X-Forwarded-For` itself (append to it, or replace it); most do by
default. When the header arrives from an address that isn't in the list, the server log says
so once.

## Local networks

`server.local_networks`: address ranges, default the private IPv4 ranges (`10.0.0.0/8`,
`172.16.0.0/12`, `192.168.0.0/16`), loopback (`127.0.0.0/8`, `::1`), link-local
(`169.254.0.0/16`, `fe80::/10`) and IPv6 unique-local (`fc00::/7`).

A playback from an address in these ranges is local; one from anywhere else, or from an
address the server can't tell, is remote. Remote playbacks get the
[bitrate limit for remote streams](#bitrate-limit-for-remote-streams), and count toward the
remote streams a role allows each of its accounts (Server → Roles). Server → Activity marks
them. A playback stays local or remote for as long as it runs, by the address it started
from, also when its quality changes.

The address is the one sign-in throttling uses, so behind a reverse proxy the proxy must be
in [trusted proxies](#trusted-proxies), or every playback seems to come from the proxy.

`100.64.0.0/10` isn't in the default: mobile carriers use it as well as overlay VPNs such as
Tailscale. Add it if your VPN uses it and its streams should count as local:

```toml
[server]
local_networks = ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "127.0.0.0/8", "::1",
                  "169.254.0.0/16", "fe80::/10", "fc00::/7", "100.64.0.0/10"]
```

Changes apply when saved, to playbacks started after that.

## Bitrate limit for remote streams

`playback.remote_max_bitrate_mbps`: Mbit/s, default 0 (no limit).

It caps what a [remote](#local-networks) playback is sent, like a device's own limit: a file
above it is converted to fit, at a size that bitrate can carry (a 4K film at 4 Mbit/s becomes
720p), and a stream with several qualities offers none above it. The player's Playback info
gives the server's limit as the reason. Local playbacks aren't affected. Set it a little below your upload speed, divided by how many remote streams you
expect at once. Changes apply when saved, to playbacks started after that.
[Total rate for remote streams](#total-rate-for-remote-streams) holds what all of them are sent
together.

## Total rate for remote streams

`playback.remote_total_bitrate_mbps`: Mbit/s, default 0 (no limit).

The most video the server sends to all [remote](#local-networks) playbacks together. While all of
it is in use every remote stream slows down alike, as on a slower connection: Auto goes to a lower
quality, and a quality picked by hand stops to load.

- **What counts:** video segments, and files played as they are, sent to remote playbacks. Not
  playlists, subtitles, artwork and the rest of the API, and never a local playback.
- **Each playback** is also held to about twice its own bitrate, so one device can't take the whole
  total by loading a film as fast as its connection allows. What a player loads at a start or after
  a seek goes through at once: ten seconds' worth at that rate.
- **How many streams:** one for every 2.5 Mbit/s, which is enough for 480p, and always at least one.
  100 Mbit/s has places for 40. A paused stream keeps its place, and a change of quality, sound or
  subtitles needs no second one. With every place taken a new stream is refused (503
  `remote_rate_limit`), with a message that the server sends as many as its connection carries and
  to try again in a moment.
- **When a change applies:** when saved, also to video already on its way. What was on its way while
  there was no total goes on unheld; the next request is held. A smaller total ends no stream: new
  ones are refused until enough have ended.
- **Which value:** below your connection's upload speed, with room left for whatever else uses it.
  The [limit for one stream](#bitrate-limit-for-remote-streams) works beside it: that one says how
  good one stream may be, this one what all of them may take.

## Sites that may embed TruckBed

`server.frame_ancestors`: default empty.

Browsers refuse to show TruckBed inside another site's page, so a hostile page can't put it in
a hidden frame and trick a signed-in person into clicking something. A dashboard that shows
your apps in frames (Homarr, Organizr and the like) has to be listed here, as the address
you open it at:

```toml
[server]
frame_ancestors = ["https://dash.example.com", "http://192.168.1.5:7575"]
```

`https://*.example.com` covers every subdomain, and `*` allows every site, which gives the
protection up. Changing it needs a restart.

Signing in inside the frame only works when the dashboard and TruckBed are on the same site:
the same host name or IP address (ports may differ), or subdomains of one domain. Browsers
don't send TruckBed's sign-in cookie to a frame on an unrelated site.

## Demo mode

`server.demo`: default off.

For a server that shows TruckBed to strangers. Anyone who can reach the server may enter without
an account, as a visitor: a throwaway account with no password, which only the browser or app
that entered is signed in to. Entering is an API call (`POST /api/v1/auth/demo`); the sign-in page
offers it as "Try the demo".

- **What a visitor sees:** every library, and the dashboard: the settings and their values (never
  passwords or keys), library folders, plugins, server load, and the accounts that aren't
  visitors, without their email addresses or how they sign in. Not other visitors, the search for a title's match, the server log, the machine's
  folders, what plugins show or where notifications go.
- **Look at first:** the history of settings changes is among what they see. The role below
  starts without the Notifications area: with it, visitors read where notifications go (an email
  address, an ntfy topic), and a topic works like a password.
- **What a visitor may change:** only their own things: what they watched, playlists, views,
  preferences and their signed-in devices. Everything else is refused, their own name, picture
  and sign-in included.
- **How long they stay:** until 24 hours after their last request. Then the account is deleted
  with everything it owns, their address and browser name too. There are at most 500 visitors: one
  more takes the place of the one idle longest, if that is for more than 15 minutes, and is turned
  away otherwise.

Visitors share a role, "Demo visitor", made when the first one enters. Change it in Server → Roles
like any other: take a settings area out of it to hide those settings, or limit its libraries. It
never lets a visitor manage accounts or read the log, whatever you tick.

Turn it on only on a server whose settings strangers may read. Changes apply when saved.
Turning it off refuses every visitor's next request; their accounts are deleted once their
24 hours are over.

## Anyone can create an account

`auth.open_signup`: default off.

With it on, the sign-in page shows "Create account" to everyone who can reach the server.
Only turn it on if that's what you want: on a server reachable from the internet it means
anyone. Accounts made this way get the default role. They see no library until you give
them access, unless `auth.signup_all_libraries` is on: then they see the default role's
libraries. To let specific people in, send an invite link instead (Server → Users → Invite):
it works whatever this setting is, says which role the new account gets and which libraries
it sees, and can be emailed.

With `auth.verify_email` on, new accounts must open a link sent to their email address before
they can sign in. Their address then counts as confirmed, so password reset links can go
there.

`auth.password_reset` puts "Forgot password?" on the sign-in page. Whatever it is, someone who
manages users can send an account the reset email from Server → Users (Edit → Send reset
email), as long as [email](#email) and the [public address](#public-address) are set up and
the account has a confirmed address.

## Require two-step sign-in

`auth.require_mfa`: `off` (default), `admins` or `everyone`. `admins` covers everyone whose
role manages a part of the server: the built-in Admin role and every role with at least one
permission (users, libraries or plugins) or settings area.

Two-step sign-in asks for more than a password: a code from an authenticator app (with
single-use recovery codes for a lost phone), or a passkey. Everyone can turn it on for
themselves under My settings → Security. When it's required, people who haven't set it up are
asked to right after signing in, and can't use anything else until they have. That includes
you: set it up for yourself before requiring it of admins.

If someone loses their phone and their recovery codes, someone who manages users can reset
their two-step sign-in from Server → Users; they then sign in with their password alone.

Passkeys only work on the address they were added on, and browsers allow them only over HTTPS
(or on `localhost`).

## Email

`email.smtp_host`, `email.smtp_port`, `email.smtp_security`, `email.smtp_username`,
`email.smtp_password`, `email.from_address`: default empty (no email).

TruckBed sends email for password resets, address confirmations and invitations through your
mail provider's SMTP server. Typical settings: port 587 with STARTTLS, or 465 with TLS. The
sender address must usually be one your provider lets you send from. "Send test email" on the
Users page checks the settings. Links in the emails need the [public address](#public-address).
Changing the server, the port or the security asks for the password again, so a saved password
only goes to the server it was entered for. You can also remove it there. A password set by an
environment variable is typed once more to confirm the change; it is compared with the
variable's and not saved, and it can't be removed on the dashboard.

## Log detail

`logging.level`: default `info`.

One of `error`, `warn`, `info`, `debug` or `trace`, from quietest to noisiest. It can also
be set per part of the server, e.g. `info,truckbed_transcode=debug` logs the ffmpeg command
lines of each conversion. The `RUST_LOG` environment variable, when set, wins. Server → Logs
shows the recent log live.

A word on its own has to be a level; a part of the server always comes with one
(`truckbed_api=debug`). A value that can't be read as a filter, a misspelled level included,
is refused when you save it. One that got into
`truckbed.toml` another way doesn't stop the server: it starts with `info`, and the dashboard
says so.

## System metrics

`metrics.enabled`: default on. `metrics.retention_days`: default 30 (1–365). Both apply after
a restart.

The server measures its processor, memory, graphics card and network use every 10 seconds for
the graphs on Server → Activity, under Metrics. What it measures is what its environment shows it:

- **Processor and memory:** in a container, the container's own share (its cgroup), and the
  memory total is the container's limit when one is set (`--memory`, `mem_limit`), otherwise
  the machine's memory. On a machine without a container, the whole machine. Page cache the
  kernel can drop at once doesn't count as used. Only measured on Linux.
- **Graphics card:** the card transcoding uses when there is one. AMD cards are read from the
  kernel's files for the card (`gpu_busy_percent`, `mem_info_vram_used`), so in Docker the
  `--device /dev/dri` that transcoding needs is enough. NVIDIA cards are read through NVML,
  the driver's management library, which the NVIDIA Container Toolkit passes in with
  `--gpus all`; without it the page says the card's use can't be read. Intel cards aren't
  measured yet *(planned)*.
- **Network:** the bytes the server itself sends and receives over HTTP (video, pictures,
  pages, uploads), as they go over the network (compressed where they are compressed). Other
  programs on the machine, and the network card's own counters, don't count.

Samples wait in memory and are written to the database about once a minute and when the
server stops. Samples older than a day are averaged into 5-minute points, and points older
than `retention_days` are deleted, so 30 days take a few megabytes. Turning recording off
keeps what was recorded until it is older than the retention.

## Notification webhooks

Server → Notifications sends to Discord, ntfy, Telegram, email or a webhook. A **webhook**
destination gets a JSON `POST` for each notification:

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

- `type`: what happened: `playback_started`, `playback_stopped`, `titles_added`, `sign_up`,
  `invite_used`, `sign_in_lockout`, `scan_failed`, `transcode_failed`, `plugin_stopped`, or
  `test` from the Send test button.
- `title` and `text`: the notification in words, as the other kinds show it.
- `time`: when it happened, in Unix milliseconds.
- `fields`: the server event's own fields, as [plugins](plugins.md#events) get them
  (`titles_added` is a scan's `library_scan_finished`, plus `itemIds`, the titles it added).
  New fields can appear; ignore what you don't know.

Any answer from 200 to 299 counts as delivered. The URL may be on your own network. A `307` or
`308` redirect is followed. Any other redirect would lose the notification on the way, so it
counts as a failure that names where the service moved: enter the new address.

How every kind is delivered:

- Nothing waits for a notification: they queue (at most 256; when full, the oldest goes) and
  are sent in the background, one at a time per destination.
- A network error, a `429` (its `Retry-After` honored, up to a minute) or a `5xx` is tried
  again after 2, 10 and 30 seconds. Any other answer is final.
- An email is tried again when the mail server doesn't answer or refuses for now. A refusal for
  good, such as a wrong password, isn't: repeated failed sign-ins can lock a mail account.
- The same title and text go to a destination at most once in 5 minutes, so a sign-in attack
  or a flapping folder doesn't flood it.
- A notification that couldn't be delivered shows on the problems list until one is
  delivered, or the destination is changed, turned off or deleted. The service's answer is
  shown without the destination's secret (its URL or token).

## Shutdown grace period

`server.shutdown_grace_secs`: default 5. Applies after a restart.

When the server is asked to stop, it tells everyone watching and gives open connections this
long to finish; a video that is being sent can use all of it. Then it writes the last of the watch
history and the metrics, waits up to 3 seconds for notifications that are being sent, and
closes the database. If it is killed before that, the end of what was playing is missing from
the history (the database itself survives it).

Docker kills a container 10 seconds after asking it to stop, unless you give it longer.
`docker/compose.yaml` sets 30 seconds (`stop_grace_period: 30s`); with `docker run`, add
`--stop-timeout 30`. If you raise the grace period, keep that time at least 10 seconds above
it.

## Backing up and upgrading

**What to back up.** Everything the server can't make again is in the config folder and the
data folder: `truckbed.toml`, the database (`truckbed.db`: accounts, libraries, watch history,
playlists), `metadata/`, `branding/` and `plugins/`. In the container both are `/config`, the
one volume. Without it they are the folders the server names in the first line of its log. The
cache folder and your media don't belong in it. A backup holds password hashes and saved
passwords, so keep it as private as the server. "Back up settings" in the dashboard (Server →
About) only exports changed settings, and only those your role holds: it has no accounts or
watch history.

**With the server stopped,** copy the whole folder:

```sh
docker stop truckbed
cp -a config config-backup
docker start truckbed
```

**With the server running,** don't copy `truckbed.db` itself: the latest changes are in
`truckbed.db-wal`, and a copy of the two can be torn. Let SQLite make the copy (the `sqlite3`
program on the host, as the user the server runs as), then copy the other files as they are:

```sh
sqlite3 config/truckbed.db "VACUUM INTO 'truckbed-backup.db'"
```

**To restore,** stop the server, put the folder back with the same owner (`PUID`/`PGID`), and
start the same version of TruckBed or a newer one. A `truckbed-backup.db` goes back as
`truckbed.db`; delete `truckbed.db-wal` and `truckbed.db-shm` when you put it there.

**Upgrading.** A new version may have to change the database. It does that when it starts, and
it copies the database first, to `truckbed.db.schema-<number>` beside it (the number is the
version of the database's layout). The server answers once both are done; the log says when the
copy starts, its size and how long it took.

- **Space:** the copy is about as big as `truckbed.db`, and the change itself can need as much
  again for a moment. Have twice the size of `truckbed.db` free.
- **If the copy fails** (a full disk, a folder that can't be written), the server doesn't start,
  the log says why, and the database is as it was. Fix that and start it again.
- **The three newest copies are kept.** You can delete them once you're happy with the new
  version. They are no replacement for a backup: they are on the same disk and hold only the
  database.

**To go back after a failed upgrade:**

1. Stop the server.
2. In the data folder (`/config` in the container), move `truckbed.db`, `truckbed.db-wal` and
   `truckbed.db-shm` somewhere else.
3. Rename the `truckbed.db.schema-<number>` the upgrade made to `truckbed.db`. If it made
   several (it started more than once), take the one with the lowest number: the others hold
   a database that was changed halfway.
4. Start the version of TruckBed you had before. The newer one would upgrade the copy again,
   and an older one doesn't start with a database a newer one has changed.

What happened after the upgrade (watched titles, new accounts) isn't in the copy. Settings only
the newer version has are [ignored](#settings-truckbed-doesnt-know) by the older one.
