import { useEffect, useEffectEvent } from "react";
import { flushReports, reportProgress, stopPlayback, useRefreshAfterPlayback, type PlayerMessage, type ProgressAnswer, type SessionFate } from "@/api/playback";
import type { PlaybackSession } from "./session";
import type { Player } from "./types";

/**
 * The position and state are reported this often, paused or not (plus on play, pause, seek,
 * end and page hide): the reports are also what keeps a direct-play session alive, and any
 * session while it is paused. A finished title's playback is ended instead (`onFinished`).
 */
const REPORT_EVERY_MS = 10_000;

/**
 * Tells the server where the player is and what it is doing, and passes on what it answers. It
 * follows the engine by itself, so nothing else in the player sends a report. As the player closes
 * it sends the last one and ends the playback.
 */
export function useReports({
  player,
  session,
  itemId,
  durationMs,
  messagesWaiting,
  onMessages,
  onOver,
  onFinished,
}: {
  player: Player | null;
  session: PlaybackSession;
  itemId: number;
  durationMs: number | null;
  /** Counts up when a message for the viewer waits on the server: it comes with a report's answer. */
  messagesWaiting: number;
  onMessages: (messages: readonly PlayerMessage[]) => void;
  /** The server says session `id` isn't live any more, with the message of who stopped it, if any. */
  onOver: (id: string, fate: Exclude<SessionFate, "live">, message: PlayerMessage | null) => void;
  /** The server has the last report of session `id`, whose title has played to its end. */
  onFinished: (id: string) => void;
}) {
  const answered = useEffectEvent((id: string | null, finished: boolean, answer: ProgressAnswer) => {
    if (answer.messages.length) onMessages(answer.messages);
    if (!id) return;
    if (answer.fate !== "live") onOver(id, answer.fate, answer.stopMessage);
    else if (finished && answer.received) onFinished(id);
  });

  /**
   * `always`: the timer's reports and a change of state go out even at an unchanged position; other
   * callers skip a report that says nothing new. A finished title is reported by the timer again
   * until the server has it.
   */
  const report = useEffectEvent((how: { always?: true; keepalive?: true } = {}) => {
    if (!player) return;
    const said = session.report(player, durationMs, how.always ?? false);
    if (!said) return;
    const finished = player.ended;
    const bandwidth = player.stats().bandwidth;
    void reportProgress(itemId, { ...said, ...(bandwidth ? { bandwidthBps: Math.round(bandwidth) } : {}) }, how.keepalive).then((answer) => answered(said.sessionId, finished, answer));
  });

  useEffect(() => {
    if (!player) return;
    const offs = [
      player.on("ready", () => session.loaded()),
      player.on("play", () => report({ always: true })),
      player.on("pause", () => report({ always: true })),
      player.on("seeked", () => report()),
      player.on("ended", () => report()),
    ];
    return () => offs.forEach((off) => off());
  }, [player, session]);

  useEffect(() => {
    if (messagesWaiting) report({ always: true });
  }, [messagesWaiting]);

  const refreshAfterPlayback = useRefreshAfterPlayback();
  const refreshTitles = useEffectEvent(() => refreshAfterPlayback(itemId));
  const sendWaiting = useEffectEvent(() => flushReports(itemId));

  // Periodic reports, plus a final one when the page is hidden or the player unmounts. The
  // session ends with the player, unless its title finished and it has ended; a page that comes
  // back from the browser's page cache learns so from its next report and carries on in a new one.
  useEffect(() => {
    const endPlayback = () => {
      if (!session.isFinished) stopPlayback(session.id);
    };
    const timer = window.setInterval(() => report({ always: true }), REPORT_EVERY_MS);
    const onPageHide = () => {
      report({ keepalive: true });
      sendWaiting();
      endPlayback();
    };
    const onVisibility = () => {
      if (document.visibilityState === "hidden") report({ keepalive: true });
    };
    window.addEventListener("pagehide", onPageHide);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("pagehide", onPageHide);
      document.removeEventListener("visibilitychange", onVisibility);
      report({ keepalive: true });
      endPlayback();
      session.close();
      refreshTitles();
    };
  }, [session]);
}
