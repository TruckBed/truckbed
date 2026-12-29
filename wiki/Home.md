TruckBed is a media server you run yourself: point it at your movies and shows, and watch them in a browser on a computer, phone or TV, with an account for each person you share them with. It runs without any configuration. When you want it to behave differently, you can change its choices in the dashboard, in `truckbed.toml` or with environment variables.

> [!WARNING]
> **TruckBed is pre-alpha.** There are no releases yet, the database layout still changes, and it probably isn't ready to hold your library. You build it from source to try it. If you point it at your own library, mount the library read-only.

## Start here

1. [Installation](Installation): build the image, start it and make your admin account.
2. [Configuration](Configuration): where settings live and which one wins.

## Libraries and video

- [Libraries and metadata](Libraries-and-metadata): new files, artwork, TMDB and local `.nfo` files.
- [Hardware transcoding](Hardware-transcoding): give TruckBed your graphics card, and set how much it converts.
- [Qualities made ahead of time](Qualities-made-ahead-of-time): for a machine that can't convert as fast as it plays.

## People and access

- [Network and remote access](Network-and-remote-access): reverse proxies, HTTPS and limits for streams away from home.
- [Accounts and sign-in](Accounts-and-sign-in): sign-up, invites, two-step sign-in and email.
- [Demo mode](Demo-mode): let strangers look around without an account.

## Keeping it running

- [Monitoring and notifications](Monitoring-and-notifications): logs, graphs and messages when something happens.
- [Backups and upgrades](Backups-and-upgrades): what to copy, how to restore and how to go back.

## Making it yours

- [Branding and themes](Branding-and-themes): your server's name, logo and colors.
- [Plugins](Plugins): add features without changing the server.

## Developing TruckBed or building on it

Architecture, decisions and the plugin author's reference are in the repository's [`docs/`](https://github.com/TruckBed/truckbed/tree/main/docs) folder.
