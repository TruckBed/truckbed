<div align="center">

<h1><img src="docs/logo/truckbed.svg" alt="TruckBed" width="240"></h1>

**The self-hosted media server that leaves every decision to you. It works the moment it starts, and nothing it does is out of your hands. Built in Rust.**

[![CI](https://github.com/TruckBed/truckbed/actions/workflows/ci.yml/badge.svg)](https://github.com/TruckBed/truckbed/actions/workflows/ci.yml) [![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

[Screenshots](#screenshots) · [Features](#features) · [Running it](#running-it) · [Development](#development) · [Roadmap](#roadmap) · [Docs](#documentation)

<img src="docs/screenshots/hero.webp" alt="TruckBed on a TV in 10-foot mode, on a laptop showing a title's details page, and on a phone">

</div>

> [!WARNING]
> **Pre-alpha.** TruckBed is under active development and probably isn't ready to hold your library yet: there are no releases, and the database schema still changes. Build it from source to try it, and feel free to contribute! If you do point it at your own library, make sure to mount the library readonly.

## What is TruckBed?

TruckBed streams your movies and shows to every screen you own. Setup is one container and a folder of media: it finds your graphics card, fetches the artwork and plays each file the way the device in front of it needs. You never have to open the settings.

When you do, the depth is there. The choices TruckBed makes for you are settings, each with a default you can change in one dashboard, in a config file or by environment variable. You decide who watches what and at which quality, how many streams leave your network and how fast, what your graphics card converts and what it never touches.

It is also a base to build on. Put your own name, logo and colors on it, set your own sign-up rules, and extend it with sandboxed plugins against a typed API. The film shelf at home and a streaming service with your name on it are the same server, set up differently.

- **It works unconfigured.** One container, a one-time setup token, your folders. Local `.nfo` files and artwork come first, TMDB fills in the rest.
- **Every choice is yours.** Every setting is in one dashboard, with search, defaults and reset per field, an audit log, and export and import. Roles decide what differs between people.
- **It carries your name.** Your server's name and logo on the app, the sign-in page and the browser tab, with built-in themes and ones you make yourself.
- **It is a base to build on.** WebAssembly plugins in a sandbox, an OpenAPI contract with a generated client, events and webhooks.

## Screenshots

![Home: continue watching and recently added rows over poster artwork](docs/screenshots/home.jpg)

| Title details | Player |
|---|---|
| ![Details page with backdrop, metadata line and Resume button](docs/screenshots/details.jpg) | ![The player on Spring, with the scrub bar and controls](docs/screenshots/player.jpg) |
| **Library** | **Server settings** |
| ![A movie library as a poster grid with filter chips](docs/screenshots/library.jpg) | ![Server → Transcoding settings, generated from the settings schema](docs/screenshots/settings.jpg) |

<table>
<tr><th>10-foot TV mode</th><th>Phone</th></tr>
<tr>
<td><img src="docs/screenshots/tv.jpg" width="640" alt="Home in 10-foot TV mode with a card focused by the D-pad"></td>
<td><img src="docs/screenshots/phone.jpg" width="200" alt="Phone layout with the bottom tab bar"></td>
</tr>
</table>

<sub>Shown with <a href="https://studio.blender.org/films/">Blender Studio's open movies</a> (© Blender Foundation, licensed CC BY; their artwork is the studio's own) and a few public domain films. Titles, descriptions and the public domain films' artwork come from <a href="https://www.themoviedb.org/">TMDB</a>.</sub>

## Features

What works today:

**Library**
- Movie and TV libraries (series → seasons → episodes), watched for changes, with periodic rescans for NFS/SMB shares that don't report them. A scan fills in titles and artwork quickly; reading every file (ffprobe, the seek index) runs in the background and can be paused.
- Metadata from local Kodi-style `.nfo` files and artwork first, then [TMDB](https://www.themoviedb.org/). Multiple versions of a title, chapters, commentary tracks and external subtitles are picked up.
- Fix a wrong match from a title's page: search TMDB by title or id, pick the right entry, or go back to automatic matching.
- Watch state and resume per user, "next episode", and audio and subtitle choices remembered per series. Default audio and subtitle languages per user, with a role's defaults for users who set none.
- Libraries sort by title, date added, release date, rating, runtime, size or resolution, and group by genre. How many titles Continue watching shows, and how far back it looks, are server settings.
- Playlists of movies and episodes per user, filled from any title's menu or a selection and played in order, with a per-role switch.
- A watch history per user, with statistics (time watched, devices, how titles played) and the most played movies and series for admins. Clearing it starts watched marks and Continue watching over.

**Playback**
- Direct play when the device can, repackaging (remux) when only the container is wrong, and conversion (transcode) only when it must. The player's info overlay says which, and why.
- **Adaptive bitrate streaming** (HLS, fMP4): a ladder of qualities per playback, where only the quality a player is actually pulling gets converted. All qualities share one segment timeline, so switching is seamless, and the server stops offering a quality its converter can't keep up with.
- **GPU conversion** through VAAPI (AMD and Intel on Linux) and NVENC (NVIDIA), falling back to the processor automatically, with a switch per codec for decoding on the card, and separate caps on conversions at once for the card and the processor, where 0 turns conversion off. HDR → SDR tone-mapping, and burned-in image (PGS/VobSub) or styled ASS subtitles when a device can't draw them itself.
- **Qualities made ahead of time:** `truckbed-server prepare` makes each quality, audio track and image subtitle of a library once, and a server with no fast encoder plays them from a folder.
- A player that matches the app: audio, subtitle and quality menus with readable track names, subtitle timing and styling, chapter ticks, keyboard shortcuts, and casting where the browser supports it.

**Accounts**
- First-run setup with a one-time token. Roles you define: which libraries a role sees, whether it sees file details, which parts of the server it manages, and how many streams from outside your local network each of its accounts may run at once.
- Remote streams: you say which networks are local; streams from anywhere else can be held to a bitrate limit each and to a total rate all together, and Activity shows which streams are remote.
- Optional open sign-up, invite links, email confirmation and password reset over SMTP.
- Two-step sign-in with an authenticator app (plus recovery codes) or passkeys, optionally required for admins or everyone. Passwordless sign-in with a passkey.
- Quick connect: a TV shows a code, you approve it from your phone.
- Admins see when each account was last active, list the accounts inactive for 3, 6 or 12 months, and can email someone a password reset link.
- Demo mode: anyone can look around without an account, the dashboard included. Visitors change only their own data, and are deleted 24 hours after their last visit.

**Dashboard**
- Every server setting in one place, rendered from the typed settings registry, so nothing can be missing: search, defaults and reset per field, a restart flow, an audit log, export/import.
- **Themes:** four built in (two dark, one light and an animated one), plus custom themes made in a configurator with a live preview. The server has a theme, and a role decides whether its users pick their own.
- **Branding:** the app, the sign-in page and the browser tab show the server's name, and an uploaded logo (PNG, JPEG or WebP) in place of TruckBed's mark.
- Notifications to Discord, ntfy, Telegram, email or any webhook when someone starts watching, titles are added, someone signs up or something fails, each destination with its own events.
- Live activity (scans, what's playing, conversion speed), a live log tail and a single "problems" indicator for admins. Admins can message someone watching (or everyone), stop a stream with a message, end playbacks left paused, and leave a message for players when the server restarts. Graphs on the same page show the server's processor, memory, graphics card and network use over the last hour up to 30 days.

**Plugins**
- WebAssembly plugins in a sandbox: they react to server events, add metadata sources, run scheduled tasks, answer HTTP requests from signed-in accounts, add their own results, with actions, to search, and add pages to the app (sandboxed, themed like it; scripts only for plugins the owner trusts completely). They reach only the sites, storage and events an admin approved when turning them on. Install by upload in the dashboard or by dropping a file into the plugins folder; no restart.
- Three example plugins are in the source, not in the server or its image: a webhook notifier (JSON, Discord, Slack), Wikidata metadata and TheTVDB metadata (with your own key). Build them with `dev/scripts/plugins.sh` and upload the `.wasm` files. The interface and Rust SDK are MIT/Apache-2.0, so plugins can use any license ([running plugins](https://github.com/TruckBed/truckbed/wiki/Plugins), [writing them](docs/plugins.md)).

**One UI for every screen**
- Desktop, tablet, phone and TV are all first-class: a 10-foot mode with spatial D-pad navigation and remote Back keys, touch gestures and bottom sheets on phones, full keyboard control, a command palette (`Ctrl/⌘+K`), multi-select with bulk actions, a filter builder and saved smart views.
- Runs on **Chromium 85**, the engine in 2022 Samsung TVs. CI checks it on a real Chromium 85 build, reports JS sizes against TV budgets, and runs axe accessibility checks and pixel baselines at four screen sizes.

Not yet: Intel QSV conversion, packaged TV/mobile/desktop apps, music and books. See the [roadmap](#roadmap).

## Running it

TruckBed runs on Linux (x86_64 and aarch64) and as a Docker image. There are no releases yet, so build the image yourself. Docker is all the host needs:

```sh
git clone https://github.com/TruckBed/truckbed.git && cd truckbed
docker build -f docker/Dockerfile -t ghcr.io/truckbed/truckbed:dev .
docker run -d --name truckbed -p 8420:8420 \
    -v ./config:/config \
    -v /path/to/media:/media:ro \
    --tmpfs /cache \
    ghcr.io/truckbed/truckbed:dev
```

Open `http://<host>:8420` and enter the one-time setup token, which proves you're the server's owner. It's printed in the server log and saved in the config folder (`docker exec truckbed cat /config/setup-token`). Create your admin account, then add libraries by their paths *inside the container* (`/media/movies`).

That is all a first server needs. The [wiki](https://github.com/TruckBed/truckbed/wiki) is the guide to everything after it:

- [Installation](https://github.com/TruckBed/truckbed/wiki/Installation): Compose, graphics cards, users and folders.
- [Configuration](https://github.com/TruckBed/truckbed/wiki/Configuration): the dashboard, `truckbed.toml` and environment variables.
- [Hardware transcoding](https://github.com/TruckBed/truckbed/wiki/Hardware-transcoding) and [qualities made ahead of time](https://github.com/TruckBed/truckbed/wiki/Qualities-made-ahead-of-time).
- [Network and remote access](https://github.com/TruckBed/truckbed/wiki/Network-and-remote-access): reverse proxies, local networks, limits for remote streams.
- [Accounts and sign-in](https://github.com/TruckBed/truckbed/wiki/Accounts-and-sign-in), [branding and themes](https://github.com/TruckBed/truckbed/wiki/Branding-and-themes), [plugins](https://github.com/TruckBed/truckbed/wiki/Plugins).
- [Backups and upgrades](https://github.com/TruckBed/truckbed/wiki/Backups-and-upgrades).

## Development

TruckBed is a Rust server (tokio, axum, SQLite through sqlx, ffmpeg as a subprocess) and a React and TypeScript web UI, in one repository. Day-to-day work uses a host toolchain (rustup, Node, pnpm); one command runs every lint and test in a Docker dev image:

```sh
dev/truckbed image    # build the dev image (once, and when dev/Dockerfile changes)
dev/truckbed check    # every lint and test; it must pass before work is merged
```

- [`docs/development.md`](docs/development.md): setting up, the commands, the test layers, CI and what gets published.
- [`docs/architecture.md`](docs/architecture.md): how TruckBed is built and why, and the repository's layout.
- [`CONTRIBUTING.md`](CONTRIBUTING.md) and [`AGENTS.md`](AGENTS.md): how to send a change, and the working rules, for people and AI agents alike.

TruckBed is a clean-room design: don't copy or consult the source code of Jellyfin, Emby or Plex.

## Roadmap

| | Status |
|---|---|
| Library and metadata: movies and TV, scanning, local files and TMDB, watch state | ✅ Done |
| Playback: direct play, remux, transcoding in software and on AMD/Intel (VAAPI) and NVIDIA (NVENC) GPUs | ✅ Done |
| Adaptive bitrate streaming | 🧪 Built, untried |
| Accounts: sign-up, invites, email, two-step sign-in, passkeys, quick connect | ✅ Done |
| Dashboard and settings | ✅ Done |
| Notifications: Discord, ntfy, Telegram, email, webhooks | 🧪 Built, untried |
| One UI for desktop, tablet and phone | ✅ Done |
| 10-foot TV mode | 🧪 Built, untried |
| WebAssembly plugins | ✅ Done |
| Intel QSV conversion | Next, waiting on test hardware |
| Android TV app | Next: a trial on real devices |
| Desktop and mobile apps | Planned |
| Deeper branding: favicon and app icon, the sign-in page, emails and notifications in your own words | Planned |
| A guided first run: first library, hardware check, remote access | Planned |
| Automation: API keys, and libraries, roles and accounts declared in the config file | Planned |
| Sign-in through your own identity provider (OIDC, LDAP) | Planned |
| Translations of the UI | Planned |
| webOS and Tizen apps | On hold until a TV is available to test on |
| Later: intro/credit markers, trickplay, offline downloads, watch-together, music, books, Postgres, conversion on other machines | Planned |

🧪 **Built, untried:** it works in the tests, but nobody has tried it in its real setting (a slow network, a TV, the real services).

[`docs/roadmap.md`](docs/roadmap.md) has the direction, the detailed status and what's next; [`docs/known-issues.md`](docs/known-issues.md) has what is known to be wrong or untried.

## Documentation

**Running a server:** the [wiki](https://github.com/TruckBed/truckbed/wiki). Its pages are written in this repository's [`wiki/`](wiki/) folder and published from there.

**Developing TruckBed, or building on it:**

| File | What |
|---|---|
| [`docs/architecture.md`](docs/architecture.md) | How TruckBed is built and why; the repository's layout |
| [`docs/development.md`](docs/development.md) | Building, testing, CI and releases |
| [`docs/decisions.md`](docs/decisions.md) | Decisions already made, and the reasons |
| [`docs/roadmap.md`](docs/roadmap.md) | Direction, status, what's next, open questions |
| [`docs/known-issues.md`](docs/known-issues.md) | Known defects, limits and untried paths |
| [`docs/plugins.md`](docs/plugins.md) | The plugin author's reference |
| [`plugin-api/README.md`](plugin-api/README.md) | Writing a plugin with the SDK |
| [`DESIGN.md`](DESIGN.md) | The UI source of truth: principles, tokens, components, input methods, accessibility |
| [`CONTRIBUTING.md`](CONTRIBUTING.md) | Setting up, making a change, AI-assisted contributions |
| [`AGENTS.md`](AGENTS.md) | Working rules for contributors and AI agents |
| [`dev/demo/README.md`](dev/demo/README.md) | The demo library: its list, its build script and what is left out |
| [`docs/IDEA.md`](docs/IDEA.md) | The brief the project started from |

**The project:** [`SUPPORT.md`](SUPPORT.md) (where to ask and report), [`SECURITY.md`](SECURITY.md) (reporting a security problem privately), [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md), and [`dev/demo/CREDITS.md`](dev/demo/CREDITS.md) (the demo library's films and artwork, and their licenses).

## License

Copyright (C) 2026 The TruckBed contributors. TruckBed is free software under the [GPL-3.0-or-later](LICENSE); the plugin interface and SDK in [`plugin-api/`](plugin-api/) are MIT OR Apache-2.0. The bundled fonts (Atkinson Hyperlegible Next, JetBrains Mono) are under the SIL Open Font License; their license texts ship with the UI build.

The licenses of the Rust crates and npm packages built into the server and the web UI are collected at build time; Server → About links to them, and to the font licenses.

This product uses TMDB and the TMDB APIs but is not endorsed, certified, or otherwise approved by TMDB.
