import type { ServerEvent } from "@truckbed/api-client";
import { useEffect, useState, useSyncExternalStore } from "react";
import { serverUp } from "./connection";
import { followEvents } from "./eventStream";
import { streamsPaused, subscribeStreams } from "./live";

/**
 * The player's own live feed (`GET /api/v1/events`): the player screen sits outside the app
 * shell, whose feed (`events.ts`) isn't open meanwhile. It listens for two things:
 *
 * - `playback_message` for the viewer: `messages` counts up, so the player reports at once
 *   and gets the message in the answer;
 * - `server_stopping`, the server's last event before it stops or restarts: `stopping` holds
 *   it until the server answers `/health` again, then the feed opens again.
 */
export type ServerStopping = { restart: boolean; message: string | null };

/** While the server is away, it is asked again this long after an ask without its answer. */
const HEALTH_EVERY_MS = 2000;

export function usePlayerEvents(userId: number): { stopping: ServerStopping | null; messages: number } {
  const [stopping, setStopping] = useState<ServerStopping | null>(null);
  const [messages, setMessages] = useState(0);
  const paused = useSyncExternalStore(subscribeStreams, streamsPaused);

  useEffect(() => {
    if (stopping || paused) return;
    const onServerEvent = (e: MessageEvent) => {
      let ev: ServerEvent;
      try {
        ev = JSON.parse(String(e.data)) as ServerEvent;
      } catch {
        return;
      }
      if (ev.type === "playback_message" && ev.userId === userId) setMessages((n) => n + 1);
      else if (ev.type === "server_stopping") {
        // The stream ends next; it opens again once the server is back.
        close();
        setStopping({ restart: ev.restart, message: ev.message ?? null });
      }
    };
    const close = followEvents("/api/v1/events", { events: { server: onServerEvent } });
    return close;
  }, [userId, stopping, paused]);

  useEffect(() => {
    if (!stopping) return;
    let cancelled = false;
    let timer = 0;
    const check = async () => {
      const back = await serverUp();
      if (cancelled) return;
      if (back) setStopping(null);
      else timer = window.setTimeout(() => void check(), HEALTH_EVERY_MS);
    };
    // Not at once: the server stops listening a moment after it sends the event.
    timer = window.setTimeout(() => void check(), HEALTH_EVERY_MS);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [stopping]);

  return { stopping, messages };
}
