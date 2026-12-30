// Pure decisions the player screen makes about a stream: which qualities to offer, which
// renditions to hold or cap, whether the engine can carry on without the server, and whether a
// progress report says anything new. No React and no page: the logic specs test them directly.
import type { PlaybackState, PlayerMessage } from "@/api/playback";
import type { Player, PlayerLevel } from "./types";

/** Quality caps offered in the menu. `auto`: the best this browser plays. */
export const QUALITIES = [
  { id: "auto", maxHeight: null, maxBitrate: null },
  { id: "1080", maxHeight: 1080, maxBitrate: 8_000_000 },
  { id: "720", maxHeight: 720, maxBitrate: 4_000_000 },
  { id: "480", maxHeight: 480, maxBitrate: 2_000_000 },
  { id: "360", maxHeight: 360, maxBitrate: 1_000_000 },
] as const;
export type QualityId = (typeof QUALITIES)[number]["id"];

/** Every height the player can report for its screen (`screenHeight`, `@/platform/capabilities`). */
export const SCREEN_HEIGHTS: readonly number[] = [480, 720, 1080, 1440, 2160];

/**
 * Whether to offer a resolution for a source this tall: only clearly below it (the server's
 * ABR ladder uses the same 90% rule), since Auto already plays the source's own size. Unknown
 * heights offer everything.
 */
export function offersCap(height: number, sourceHeight: number | null | undefined): boolean {
  return !sourceHeight || height <= sourceHeight * 0.9;
}

/**
 * The highest rendition Auto may pick when the server can't encode some in realtime (`slow`):
 * the best one that keeps up, or -1 for no cap. Levels are ordered by bitrate, lowest first.
 */
export function levelCap(levels: readonly PlayerLevel[], renditions: readonly { height: number; slow: boolean }[]): number {
  const slow = new Set(renditions.filter((r) => r.slow).map((r) => r.height));
  let cap = -1;
  levels.forEach((l, i) => {
    if (!slow.has(l.height)) cap = i;
  });
  return slow.size === 0 || cap === levels.length - 1 ? -1 : Math.max(0, cap);
}

/** The best rendition at or under `maxHeight` (levels lowest bitrate first), or -1 if none is. */
export function bestLevelAtMost(levels: readonly PlayerLevel[], maxHeight: number): number {
  let best = -1;
  levels.forEach((l, i) => {
    if (l.height <= maxHeight) best = i;
  });
  return best;
}

/** hls.js waits at most this long (seconds) between two tries for a segment. */
const LONGEST_PAUSE_SEC = 8;

/**
 * Whether a segment was refused because every conversion slot is taken. The server also answers 503
 * when its encoder is late with a segment, and then asks for another try a second later. A full one
 * asks for a wait that is longer than any between two tries, which would all be refused. The two
 * waits are `RETRY_WHEN_FULL_SECS` and `RETRY_LATE_SEGMENT_SECS` in `crates/api/src/error.rs`;
 * `tests/player-logic.spec.ts` holds them to this.
 */
export function refusedAsFull(status: number, retryAfter: string | null): boolean {
  return status === 503 && Number(retryAfter) > LONGEST_PAUSE_SEC;
}

/**
 * What made a converted video, by the encoder the server names: `prepared`, made ahead of time;
 * `cpu`, `software` or none named; `gpu`, any other. Ask only about a transcode: the `copy` of
 * a repackaged video is no conversion.
 */
export function conversionBy(encoder: string | null | undefined): "prepared" | "gpu" | "cpu" {
  if (encoder === "prepared") return "prepared";
  return !encoder || encoder === "software" ? "cpu" : "gpu";
}

/** What the engine is doing, as progress reports say it. The last one, of a finished title, says paused. */
export function playbackState(p: Pick<Player, "paused" | "ended" | "loading">): PlaybackState {
  if (p.paused || p.ended) return "paused";
  return p.loading ? "buffering" : "playing";
}

/** The engine can go on without the server for now: it has buffer ahead, or has finished. */
export function canKeepPlaying(p: Pick<Player, "ended" | "loading" | "bufferedEnd" | "currentTime" | "duration">): boolean {
  if (p.ended) return true;
  if (p.loading) return false;
  return p.bufferedEnd > p.currentTime + 1 || (p.duration > 0 && p.bufferedEnd >= p.duration - 0.5);
}

/** The last progress report sent (`state: null`: none yet, the position is where the stream started). */
export type SentReport = { positionMs: number; state: PlaybackState | null };

/** Whether a report says something the last one didn't: a new state, or a position at least a second away. */
export function reportIsNews(last: SentReport, positionMs: number, state: PlaybackState): boolean {
  return !((last.state === null || state === last.state) && Math.abs(positionMs - last.positionMs) < 1000);
}

/**
 * Whether there is anything to report at 0:00: a pause, because the reports of a paused player are
 * what keeps its playback, and (`saidPaused`) what follows a pause that was reported. A stream that
 * is starting up is at 0:00 too, and says `paused` until its first frame plays: that is no pause.
 */
export function reportsAtStart(p: Pick<Player, "paused" | "ended" | "loading">, saidPaused: boolean): boolean {
  return saidPaused || (playbackState(p) === "paused" && !p.loading);
}

/** Why playback stopped, as the player screen tells it (`PlayerFailure`). */
export type PlaybackFailure = {
  /**
   * `remoteLimit`: the account's own remote streams; `remoteRate`: everyone's together;
   * `conversionOff`: the server converts nothing, and the file needs it here.
   */
  kind: "unsupported" | "network" | "server" | "remoteLimit" | "remoteRate" | "conversionOff" | "stopped" | "pausedTimeout" | "outdated";
  detail?: string;
  /** The message someone stopped the session with. */
  message?: PlayerMessage | null;
  /** `unsupported`, and the server was asked for a conversion and makes none: no quality is left to try. */
  exhausted?: boolean;
};

/**
 * Why the server has no stream for a choice: it converts no video, and the choice is subtitles only
 * it can draw, or another quality or sound (`stream`); or it is converting all it can (`busy`).
 */
export type RefusedChoice = "subtitles" | "stream" | "busy";

/** The failure a refused start leads to, by the server's code; any other refusal is `server`. */
const REFUSALS: ReadonlyMap<string, PlaybackFailure["kind"]> = new Map([
  ["remote_stream_limit", "remoteLimit"],
  ["remote_rate_limit", "remoteRate"],
  ["conversion_off", "conversionOff"],
]);
export const refusalKind = (code: string | undefined): PlaybackFailure["kind"] => REFUSALS.get(code ?? "") ?? "server";

/**
 * What to do about a start refused because the server converts no video.
 * - `device`: the conversion was the way out of an engine that failed, whose failure is the news;
 * - `back`: a choice the running stream (`playing`) wasn't started with goes back to that stream;
 * - `without-subtitles`: nothing plays yet, and the subtitles picked for it can only be drawn in;
 * - `fail`: the title itself needs a conversion here.
 * `playing` and `asked` name what shaped a stream.
 */
export function afterConversionOff({ forced, playing, asked, burning }: { forced: boolean; playing: string | null; asked: string; burning: boolean }): "device" | "back" | "without-subtitles" | "fail" {
  if (forced) return "device";
  if (playing !== null) return playing === asked ? "fail" : "back";
  return burning ? "without-subtitles" : "fail";
}

/**
 * What to do about a start refused because the server is full. A choice that needs a stream of its
 * own goes back to what played (`back`), which the server has ended for it, so it is started again.
 * A conversion that was the way out of an engine that failed (`forced`) has nothing to go back to.
 * `playing` and `asked` as in `afterConversionOff`.
 */
export function afterFullServer({ forced, playing, asked }: { forced: boolean; playing: string | null; asked: string }): "back" | "fail" {
  return forced || playing === null || playing === asked ? "fail" : "back";
}
