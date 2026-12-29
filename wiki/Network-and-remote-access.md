On your own network there is nothing to set up: open `http://<host>:8420`. The settings here are for reaching TruckBed from elsewhere, usually through a reverse proxy, and for what streams away from home may use.

## Reach it from outside through a reverse proxy

1. Put a reverse proxy (Caddy, nginx, Traefik) in front, with a certificate for your host name. It has to pass the visitor's address in `X-Forwarded-For` and must not buffer responses.
2. Set the [public address](#public-address) to the address people type.
3. Add the proxy to the [trusted proxies](#trusted-proxies), unless it runs on the same machine as TruckBed, outside containers.
4. Turn on the [HTTPS-only sign-in cookie](#https-only-sign-in-cookie), unless you also use plain `http://` at home.
5. If your upload speed is small, set a [limit for one remote stream](#bitrate-limit-for-remote-streams) and a [total](#total-rate-for-remote-streams).

## Listen address

`server.bind`: default `0.0.0.0:8420`.

`0.0.0.0` listens on every IPv4 network the machine has; `[::]` listens on IPv6 (and IPv4 too on most Linux systems); `127.0.0.1` only accepts connections from the same machine (useful behind a reverse proxy on the same host). Changing it needs a restart, and after that the dashboard is at the new address.

The container image sets this with `TRUCKBED__SERVER__BIND=0.0.0.0:8420`, so in Docker the dashboard shows it read-only. To use another port or only one host address, change what Docker publishes (`-p 127.0.0.1:8420:8420`, or `ports:` in Compose).

## Public address

`server.public_url`: default empty.

The address people use to reach TruckBed, as they'd type it in a browser, e.g. `https://media.example.com`. Links in emails (password resets, address confirmations, invitations) point here, so those emails can't be sent without it. TruckBed doesn't take the address from incoming requests for this: a forged `Host` header could otherwise make it email a reset link to someone else's site.

## Trusted proxies

`server.trusted_proxies`: default this machine only (`127.0.0.0/8`, `::1`).

Behind a reverse proxy every request seems to come from the proxy. Requests from these addresses may say who the real client is in an `X-Forwarded-For` header; from anywhere else the header is ignored, so nobody can pretend to be someone else to get around sign-in throttling. An empty list ignores the header altogether.

A proxy that runs on the same machine as TruckBed, outside containers, works without changes. Any other proxy has to be added, or everyone behind it shares one throttle and a few wrong passwords from one person lock the others out for a minute:

- **A proxy in a container** (Caddy, Traefik, nginx next to TruckBed in Compose): add the network the two share, e.g. `172.18.0.0/16` (`docker network inspect <network>` shows it), or give the proxy a fixed address and add only that.
- **A proxy on another machine:** add its address, e.g. `192.168.1.5`.

List only addresses you control. Every address in the list can claim to be any client.

```toml
[server]
trusted_proxies = ["127.0.0.0/8", "::1", "172.18.0.0/16"]
```

The proxy must set `X-Forwarded-For` itself (append to it, or replace it); most do by default. When the header arrives from an address that isn't in the list, the server log says so once.

## HTTPS-only sign-in cookie

`auth.secure_cookies`: default off.

Browsers sign in with a cookie. Turn this on when TruckBed is reached over HTTPS, usually through a reverse proxy (Caddy, nginx, Traefik) that handles the certificate: the browser then never sends the cookie over plain HTTP. Leave it off if you also reach the server over plain `http://` on your network, or sign-in won't stick there. Changes apply after a restart.

## Local networks

`server.local_networks`: address ranges, default the private IPv4 ranges (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`), loopback (`127.0.0.0/8`, `::1`), link-local (`169.254.0.0/16`, `fe80::/10`) and IPv6 unique-local (`fc00::/7`).

A playback from an address in these ranges is local; one from anywhere else, or from an address the server can't tell, is remote. Remote playbacks get the [bitrate limit for remote streams](#bitrate-limit-for-remote-streams), and count toward the remote streams a role allows each of its accounts (Server → Roles). Server → Activity marks them. A playback stays local or remote for as long as it runs, by the address it started from, also when its quality changes.

The address is the one sign-in throttling uses, so behind a reverse proxy the proxy must be in [trusted proxies](#trusted-proxies), or every playback seems to come from the proxy.

`100.64.0.0/10` isn't in the default: mobile carriers use it as well as overlay VPNs such as Tailscale. Add it if your VPN uses it and its streams should count as local:

```toml
[server]
local_networks = ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "127.0.0.0/8", "::1",
                  "169.254.0.0/16", "fe80::/10", "fc00::/7", "100.64.0.0/10"]
```

Changes apply when saved, to playbacks started after that.

## Bitrate limit for remote streams

`playback.remote_max_bitrate_mbps`: Mbit/s, default 0 (no limit).

It caps what a [remote](#local-networks) playback is sent, like a device's own limit: a file above it is converted to fit, at a size that bitrate can carry (a 4K film at 4 Mbit/s becomes 720p), and a stream with several qualities offers none above it. The player's Playback info gives the server's limit as the reason. Local playbacks aren't affected.

Set it a little below your upload speed, divided by how many remote streams you expect at once. Changes apply when saved, to playbacks started after that. [Total rate for remote streams](#total-rate-for-remote-streams) holds what all of them are sent together.

## Total rate for remote streams

`playback.remote_total_bitrate_mbps`: Mbit/s, default 0 (no limit).

The most video the server sends to all [remote](#local-networks) playbacks together. While all of it is in use every remote stream slows down alike, as on a slower connection: Auto goes to a lower quality, and a quality picked by hand stops to load.

- **What counts:** video segments, and files played as they are, sent to remote playbacks. Not playlists, subtitles, artwork and the rest of the API, and never a local playback.
- **Each playback** is also held to about twice its own bitrate, so one device can't take the whole total by loading a film as fast as its connection allows. What a player loads at a start or after a seek goes through at once: ten seconds' worth at that rate.
- **How many streams:** one for every 2.5 Mbit/s, which is enough for 480p, and always at least one. 100 Mbit/s has places for 40. A paused stream keeps its place, and a change of quality, sound or subtitles needs no second one.
- **With every place taken** a new stream is refused (503 `remote_rate_limit`), with a message that the server sends as many as its connection carries and to try again in a moment.
- **When a change applies:** when saved, also to video already on its way. What was on its way while there was no total goes on unheld; the next request is held. A smaller total ends no stream: new ones are refused until enough have ended.
- **Which value:** below your connection's upload speed, with room left for whatever else uses it. The [limit for one stream](#bitrate-limit-for-remote-streams) works beside it: that one says how good one stream may be, this one what all of them may take.

## Sites that may embed TruckBed

`server.frame_ancestors`: default empty.

Browsers refuse to show TruckBed inside another site's page, so a hostile page can't put it in a hidden frame and trick a signed-in person into clicking something. A dashboard that shows your apps in frames (Homarr, Organizr and the like) has to be listed here, as the address you open it at:

```toml
[server]
frame_ancestors = ["https://dash.example.com", "http://192.168.1.5:7575"]
```

`https://*.example.com` covers every subdomain, and `*` allows every site, which gives the protection up. Changing it needs a restart.

Signing in inside the frame only works when the dashboard and TruckBed are on the same site: the same host name or IP address (ports may differ), or subdomains of one domain. Browsers don't send TruckBed's sign-in cookie to a frame on an unrelated site.
