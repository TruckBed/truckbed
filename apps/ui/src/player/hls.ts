import Hls, { PlaylistLevelType } from "hls.js/light";
import { refusedAsFull } from "./decisions";
import type { PlayerError, PlayerLevel } from "./types";

/** The part of hls.js the web player uses. */
export type HlsHandle = {
  destroy(): void;
  /** Resumes loading after a fatal network error; what's buffered stays. */
  startLoad(): void;
  levels: PlayerLevel[];
  /** Setting it picks a rendition (-1: Auto) and replaces the buffer; `loadLevel` picks one for what is loaded next. */
  currentLevel: number;
  loadLevel: number;
  /** Set together: the rendition Auto loads next, and the one it goes on from. */
  nextAutoLevel: number;
  nextLoadLevel: number;
  autoLevelEnabled: boolean;
  autoLevelCapping: number;
  /** Bits per second; `abrEwmaDefaultEstimate` until a download has been measured. */
  readonly bandwidthEstimate: number;
  readonly abrEwmaDefaultEstimate: number;
};

/**
 * A fatal media error is recovered from at most this often (hls.js detaches the element's Media
 * Source and attaches a new one); another one sooner is reported, so a source the browser can't
 * play reaches the player screen's fallback (a conversion, then the message) instead of looping.
 */
const MEDIA_RECOVERY_EVERY_MS = 30_000;

/** What a failed answer says in place of its status text when the server is full (`refusedAsFull`). */
const FULL = "every conversion slot is taken";

/** hls.js decides on another try by the status alone. This loader adds what only a header says. */
class Loader extends Hls.DefaultConfig.loader {
  load(...[context, config, callbacks]: Parameters<InstanceType<typeof Hls.DefaultConfig.loader>["load"]>) {
    super.load(context, config, {
      ...callbacks,
      onError: (answer, of, request, stats) => {
        const full = request instanceof XMLHttpRequest && refusedAsFull(answer.code, request.getResponseHeader("Retry-After"));
        callbacks.onError(full ? { ...answer, text: FULL } : answer, of, request, stats);
      },
    });
  }
}

/** hls.js's own tries for a segment that fails, but none for a rendition a full server refuses: hls.js goes on in another at once. */
function segmentPolicy() {
  const policy = Hls.DefaultConfig.fragLoadPolicy.default;
  const errorRetry = policy.errorRetry && {
    ...policy.errorRetry,
    shouldRetry: (...[, , , answer, retry]: Parameters<NonNullable<typeof policy.errorRetry.shouldRetry>>) => retry && answer?.text !== FULL,
  };
  return { default: { ...policy, errorRetry } };
}

/**
 * Plays an HLS master playlist in `video` through hls.js (Media Source Extensions). Lives in
 * its own module so hls.js and this glue load only when a browser needs them (`./web.ts`).
 *
 * Fatal errors: a media error is recovered from once (`MEDIA_RECOVERY_EVERY_MS`) where there is
 * a stream to go back to; everything else is reported. A network error is fatal only once
 * hls.js has run out of its own retries; the player screen then retries itself (`retry`, the
 * quiet retries and restarts of a lost connection, DESIGN.md §8).
 */
export function attachHls(
  video: HTMLVideoElement,
  url: string,
  startSec: number,
  on: {
    switched(level: number): void;
    levels(): void;
    /** A full server refused this rendition. hls.js has dropped the viewer's pick, if there was one, and is about to load another rendition. */
    refused(level: number): void;
    error(e: PlayerError): void;
  },
): HlsHandle {
  // startLevel -1: start on the rendition the bandwidth estimate allows, not the first
  // listed (the best, which may be a 4K transcode the server can't encode in realtime; the
  // player's encoder feedback then keeps Auto off it).
  const hls = new Hls({ startPosition: startSec, startLevel: -1, maxBufferLength: 30, backBufferLength: 30, loader: Loader, fragLoadPolicy: segmentPolicy() });
  let recoveredAt = -Infinity;
  hls.on(Hls.Events.ERROR, (_event, data) => {
    // Refused by a full server, and hls.js has found another rendition to go on in.
    if (data.frag && data.response?.text === FULL && data.errorAction?.nextAutoLevel !== undefined) {
      // A rendition's first segment goes out together with its init segment. Its refusal, when it
      // comes second, would count against the rendition gone on in, up to a fatal error.
      data.frag.initSegment?.abortRequests();
      // hls.js counts the failed segments of all renditions together. A refusal is no sign of a bad
      // connection: left in, it would shorten the tries of the next segment that does fail.
      const refused = hls.levels[data.frag.level];
      if (refused) refused.fragmentError = 0;
      on.refused(data.frag.level);
    }
    if (!data.fatal) return;
    const now = performance.now();
    // Without a playable rendition in the playlist there's nothing to attach again.
    if (data.type === Hls.ErrorTypes.MEDIA_ERROR && data.details !== Hls.ErrorDetails.MANIFEST_INCOMPATIBLE_CODECS_ERROR && now - recoveredAt >= MEDIA_RECOVERY_EVERY_MS) {
      recoveredAt = now;
      // hls.js has stopped loading at a fatal error, and would start again from `startPosition`:
      // carry on from where playback is instead.
      const at = video.currentTime;
      hls.recoverMediaError();
      hls.startLoad(at > 0 ? at : startSec);
      return;
    }
    on.error({ kind: data.type === Hls.ErrorTypes.NETWORK_ERROR ? "network" : "unsupported", detail: data.details });
  });
  // Picking a quality (`currentLevel`) makes hls.js flush the whole buffer, the frames being
  // played included, and load the new rendition there. Media Source then resumes the picture only
  // at the next keyframe after the playhead: under a remux, whose segments are the source's GOPs
  // (often 10 s), the old picture froze until then. Seeking in place once the new rendition
  // covers the playhead restarts decoding from its keyframe before.
  let resync = false;
  hls.on(Hls.Events.BUFFER_FLUSHING, (_event, data) => {
    const t = video.currentTime;
    if (data.type !== "audio" && video.readyState > 0 && data.startOffset <= t && data.endOffset > t) resync = true;
  });
  hls.on(Hls.Events.FRAG_BUFFERED, (_event, data) => {
    if (!resync || data.id !== PlaylistLevelType.MAIN) return;
    const t = video.currentTime;
    const b = video.buffered;
    for (let i = 0; i < b.length; i++) {
      if (b.start(i) <= t && t < b.end(i)) {
        resync = false;
        video.currentTime = t;
        return;
      }
    }
  });
  hls.on(Hls.Events.MANIFEST_PARSED, () => on.levels());
  hls.on(Hls.Events.LEVEL_SWITCHED, (_event, data) => on.switched(data.level));
  hls.loadSource(url);
  hls.attachMedia(video);
  return hls;
}
