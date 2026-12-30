import type { SessionInfo } from "@truckbed/api-client";
import { useEffect, useRef, useState } from "react";
import { sessionInfo } from "@/api/playback";
import { bestLevelAtMost, levelCap } from "./decisions";
import type { Rendition } from "./labels";
import type { PlaybackSession } from "./session";
import type { Player, PlayerLevel } from "./types";

/** How often the player asks the server what the stream's renditions are, and which of them it can't encode in time. */
const SPEED_CHECK_MS = 3000;

/**
 * The renditions of the stream that plays (session `sessionId`), as the server describes them, and
 * what follows for the engine: Auto keeps off the slow ones, and a session capped by a pick holds
 * the best one under its cap. Returns the one of height `height`: how it is made, and how fast.
 */
export function useRenditions({ player, session, sessionId, levels, height }: { player: Player | null; session: PlaybackSession; sessionId: string | null | undefined; levels: readonly PlayerLevel[]; height: number | null }): Rendition | undefined {
  const [told, setTold] = useState<SessionInfo | null>(null);

  // What the stream's renditions are, and encoder feedback: keep Auto off renditions the server
  // can't encode in realtime. Engines pick by bandwidth only; this caps them below the slow ones.
  useEffect(() => {
    if (!sessionId || !player) return;
    const check = () => {
      // A session that has ended has nothing to say. The engine needs the manifest first; the
      // next check catches it.
      if (session.isOver(sessionId)) return;
      if (player.levels.length === 0 || document.visibilityState === "hidden") return;
      void sessionInfo(sessionId).then((s) => {
        if (!s || session.id !== sessionId) return;
        setTold(s);
        // A picked rendition is the viewer's: the cap is for Auto.
        if (player.level === -1) player.setLevelCap(levelCap(player.levels, s.renditions));
      });
    };
    // At once: speeds measured in earlier sessions already rule renditions out, so the
    // first level picked isn't a 4K tone-mapped encode that runs at 0.4x.
    check();
    const timer = window.setInterval(check, SPEED_CHECK_MS);
    return () => window.clearInterval(timer);
  }, [player, session, sessionId]);

  // A resolution picked while the stream had no renditions, or "Try a lower quality", caps the
  // session. Once its renditions arrive, hold the best one under the cap: a picked resolution
  // is a fixed pick, the same as picking a rendition (Auto lifts it, see the quality menu).
  const pinnedSession = useRef<string | null>(null);
  useEffect(() => {
    if (!player || !sessionId || levels.length === 0 || pinnedSession.current === sessionId) return;
    const cap = session.capOf(sessionId);
    if (!cap) return;
    pinnedSession.current = sessionId;
    const best = bestLevelAtMost(levels, cap);
    if (best !== -1 && player.level === -1) player.setLevel(best);
  }, [player, session, levels, sessionId]);

  return told && told.id === sessionId ? told.renditions.find((r) => r.height === height) : undefined;
}
