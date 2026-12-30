import type { SubtitleTrack } from "@truckbed/api-client";
import { useEffect, useEffectEvent, useState } from "react";
import type { Player } from "./types";

/** Burned-in subtitle timing restarts the stream this long after the last step. */
const OFFSET_SETTLE_MS = 800;

/**
 * The chosen subtitle track on the screen, and its timing (positive = later). One the engine draws
 * (WebVTT, or its own format) is shown and shifted at once. One the server draws into the picture
 * (`burnKey`) needs another stream for a new timing: `burnedMs` is the one to ask for, once the
 * viewer has stopped stepping, and `onRetime` is called as it changes.
 */
export function useSubtitles({ player, track, burnKey, onRetime }: { player: Player | null; track: SubtitleTrack | null; burnKey: string | null; onRetime: () => void }) {
  const [offsetMs, setOffsetMs] = useState(0);
  const [burnedMs, setBurnedMs] = useState(0);

  const showKey = track && !burnKey && (track.nativeUrl || track.format === "text") ? track.key : null;
  useEffect(() => player?.setSubtitle(showKey), [player, showKey]);
  useEffect(() => player?.setSubtitleOffset?.(offsetMs), [player, offsetMs]);

  const settle = useEffectEvent(() => {
    onRetime();
    setBurnedMs(offsetMs);
  });
  useEffect(() => {
    if (!burnKey || offsetMs === burnedMs) return;
    const timer = window.setTimeout(settle, OFFSET_SETTLE_MS);
    return () => window.clearTimeout(timer);
  }, [burnKey, offsetMs, burnedMs]);

  return {
    offsetMs,
    setOffsetMs,
    burnedMs,
    /** Timing works for burned-in subtitles (the server) and for engines that can shift theirs. */
    canTime: Boolean(burnKey) || player?.setSubtitleOffset !== undefined,
    /** The choices went back to an earlier stream's: its timing, which shows where that stream has subtitles burned in. */
    goBack(toMs: number, burning: boolean) {
      setBurnedMs(toMs);
      if (burning) setOffsetMs(toMs);
    },
  };
}
