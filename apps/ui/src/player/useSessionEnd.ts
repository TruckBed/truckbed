import { useEffect, useEffectEvent, useState } from "react";
import { stopPlayback, type PlayerMessage, type SessionFate } from "@/api/playback";
import type { PlaybackSession } from "./session";
import type { Player } from "./types";
import type { PlaybackStream } from "./useStream";

/**
 * What becomes of the player when the session it plays in ends: it says so, or carries on in a new
 * one. `ended`: the title has played to its end and nothing has been played since. The callbacks are
 * for `useReports`, whose answers bring the news.
 */
export function useSessionEnd({ player, session, stream }: { player: Player | null; session: PlaybackSession; stream: PlaybackStream }) {
  const [ended, setEnded] = useState(false);
  const { connection } = stream;

  /**
   * The server says session `id` isn't live any more. Stopped by someone else (with their
   * message, if any) or paused for too long: playback stops and says so, and Retry starts it
   * again. Ended by itself (it went quiet, e.g. a tab put to sleep; the server restarted):
   * playback carries on in a new session at the same position, at once while playing, at the
   * next play while paused or finished, so nothing reloads under a viewer who paused. Acts
   * once per session; during a start a later report asks again.
   */
  const onOver = (id: string, fate: Exclude<SessionFate, "live">, message: PlayerMessage | null) => {
    if (!session.heardOver(id)) return;
    if (fate === "stopped" || fate === "paused_timeout") {
      player?.pause();
      connection.clear();
      stream.fail(fate === "stopped" ? { kind: "stopped", message } : { kind: "pausedTimeout" });
      return;
    }
    // Retry and the reconnect attempts start a session themselves.
    if (stream.failure || connection.reconnect !== null || !player) return;
    if (player.paused || player.ended) session.carryOnAtPlay();
    else stream.startAgain();
  };

  /**
   * The title has played to its end and the server knows: the playback ends here, so a page left
   * open on the last frame holds no conversion. The next play, or a seek back from the end, carries
   * on in a new one. Played again meanwhile, it goes on.
   */
  const onFinished = (id: string) => {
    if (!player?.ended || !session.finish(id)) return;
    connection.clear();
    stopPlayback(id);
  };

  /**
   * Playing again after the session ended while paused or finished: this is when the new one
   * starts, where the engine is (0:00 for a finished title played again). `fromEnd`: the viewer
   * went back from the end, which plays on, though the engine may say `paused`.
   */
  const carryOn = (fromEnd: boolean) => {
    if (!player || player.ended || (player.paused && !fromEnd)) return;
    if (session.takeCarryOn()) stream.startFrom(player.currentTime * 1000);
  };

  const onPlay = useEffectEvent(() => {
    setEnded(false);
    carryOn(false);
  });
  // After a seek back from the end an engine may play on without a `play` event.
  const onSeeked = useEffectEvent(() => carryOn(false));
  // Seeking back from the end dismisses the next-episode prompt and plays on.
  const onSeeking = useEffectEvent(() => {
    if (player && player.currentTime < player.duration - 0.5) {
      setEnded(false);
      if (ended) carryOn(true);
    }
  });
  useEffect(() => {
    if (!player) return;
    const offs = [
      player.on("play", () => onPlay()),
      player.on("seeking", () => onSeeking()),
      player.on("seeked", () => onSeeked()),
      player.on("ended", () => setEnded(true)),
    ];
    return () => offs.forEach((off) => off());
  }, [player]);

  return { ended, onOver, onFinished };
}
