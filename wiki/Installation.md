TruckBed runs on Linux (x86_64 and aarch64) as a Docker image, and Docker is all the host needs. There are no releases yet, so you build the image yourself.

## Build the image

```sh
git clone https://github.com/TruckBed/truckbed.git && cd truckbed
docker build -f docker/Dockerfile -t ghcr.io/truckbed/truckbed:dev .
```

If the build stalls while downloading packages, add `--network host` to `docker build`; it only helps when downloads stall on Docker's build network.

The one published image is `ghcr.io/truckbed/truckbed:edge`: the newest state of `main` that passed the project's tests, for x86_64 only. It isn't a release.

## Run it with docker run

```sh
docker run -d --name truckbed -p 8420:8420 \
    -v ./config:/config \
    -v /path/to/media:/media:ro \
    --tmpfs /cache \
    --stop-timeout 30 \
    ghcr.io/truckbed/truckbed:dev
```

- `-p 8420:8420` publishes the web app and the API.
- `-v ./config:/config` keeps everything TruckBed stores about your server.
- `-v /path/to/media:/media:ro` hands it your library, read-only. Put your own folder on the left.
- `--tmpfs /cache` keeps converted video in memory.
- `--stop-timeout 30` gives the server time to stop cleanly ([why](Backups-and-upgrades#shutdown-grace-period)).

## Run it with Compose

Build the image as above, edit the media path in [`docker/compose.yaml`](https://github.com/TruckBed/truckbed/blob/main/docker/compose.yaml), then:

```sh
docker compose -f docker/compose.yaml up -d
```

The file:

- uses the `ghcr.io/truckbed/truckbed:dev` image and restarts the container unless you stop it;
- publishes port 8420 and gives the server 30 seconds to stop (`stop_grace_period`);
- sets `PUID` and `PGID` to 1000;
- mounts `./config` as `/config` (relative to the folder the compose file is in) and `/path/to/media` as `/media`, read-only;
- mounts a 4 GB tmpfs at `/cache`;
- has a commented `devices:` block for an AMD or Intel graphics card.

## Set up your server

1. Open `http://<host>:8420`.
2. Enter the one-time setup token, which proves you own the server. It is printed in the server log and saved in the config folder: `docker exec truckbed cat /config/setup-token`.
3. Create your admin account.
4. Add libraries in Server → Libraries, using the paths *inside the container* (e.g. `/media/movies`).

Until the admin account exists, the server makes a new token each time it starts.

## The config and cache folders

`/config` is the one volume. It holds all the server's state: the settings file (`truckbed.toml`), the database (accounts, libraries, watch history), downloaded artwork, your logo and your plugins. [Back it up](Backups-and-upgrades).

`/cache` is disposable. Converted video is written there while it plays ([how much room it needs](Hardware-transcoding#conversion-folder)). The image doesn't declare it as a volume, so mount something there:

- A tmpfs, as above, spares your disk.
- A folder on disk also works. Converted subtitles and resized images are kept in the cache too, and then they survive a restart.

## Who the server runs as (PUID and PGID)

The container starts as root, gives `/config` and `/cache` to `PUID`:`PGID` (default 1000:1000), then runs the server as that user. Set them with `-e PUID=…` and `-e PGID=…`.

- A value of `0` for either is refused: the server never runs as root.
- Ownership is changed only when the folder itself belongs to someone else.
- Your media folder is left alone, so that user must be able to read it.

If you start the container with `--user` (or `user:` in Compose), it runs as that user unchanged. It then fixes no ownership and adds no graphics card groups, so set those up yourself.

## Health check

The image has a built-in health check: every 30 seconds it asks the server for `/health` on the address it listens on. It allows 5 seconds for an answer, gives the server 20 seconds to start and reports the container unhealthy after 3 failures in a row. You can open `http://<host>:8420/health` yourself.

## Pass in a graphics card

A graphics card converts video far faster than the processor.

- **AMD or Intel:** add `--device /dev/dri` to `docker run`, or uncomment the `devices:` block in the compose file.
- **NVIDIA:** install the [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html) on the host, then pass the card as [Hardware transcoding](Hardware-transcoding#give-truckbed-your-graphics-card) shows.

Server → Transcoding shows what was found.

## Supported platforms

- Linux on x86_64 and aarch64, using the Docker image.
- There is no native Windows or macOS build.
- The image includes Intel's VAAPI driver on x86_64 only.
