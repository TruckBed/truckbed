import { onlineManager } from "@tanstack/react-query";
import { useSyncExternalStore } from "react";
import { browserTimers } from "@/lib/timers";
import { createReachability } from "./reachability";

/**
 * Whether the server is reachable (DESIGN.md §9 "Offline"). A request failing at the network
 * level marks it unreachable; while unreachable, `/health` is polled and the first success
 * flips it back. TanStack Query is told through `onlineManager`, so it pauses queries and
 * mutations while offline and refetches when the server comes back (stale data stays visible).
 */

const connection = createReachability({
  health: serverUp,
  timers: browserTimers,
  retryMs: 4000,
  onChange: (reachable) => onlineManager.setOnline(reachable),
});

export const reportUnreachable = connection.reportUnreachable;
export const reportReachable = connection.reportReachable;

/** How long an ask waits for its answer, where the caller doesn't say. */
const HEALTH_TIMEOUT_MS = 5000;

/**
 * The one place that asks `/health`: the answer, or `null` for none within `timeoutMs`. No answer
 * marks the server unreachable, as for any other request, and the server's own marks it reachable.
 * An error page from a proxy in front of it does neither.
 */
async function askHealth(timeoutMs: number): Promise<Response | null> {
  const abort = new AbortController();
  const timeout = window.setTimeout(() => abort.abort(), timeoutMs);
  try {
    const answer = await fetch("/health", { cache: "no-store", signal: abort.signal });
    if (answer.ok) reportReachable();
    return answer;
  } catch {
    reportUnreachable();
    return null;
  } finally {
    window.clearTimeout(timeout);
  }
}

/** Whether anything answers for the server, now: a proxy's error page is an HTTP error, not a lost connection. */
export async function serverAnswers(timeoutMs: number): Promise<boolean> {
  return (await askHealth(timeoutMs)) !== null;
}

/** Whether the server itself answers, now: a proxy's error page in front of a stopped server doesn't count. */
export async function serverUp(): Promise<boolean> {
  return (await askHealth(HEALTH_TIMEOUT_MS))?.ok ?? false;
}

// The browser knowing it's offline is a strong hint too; back online, ask at once.
window.addEventListener("offline", reportUnreachable);
window.addEventListener("online", connection.probeNow);

export const serverReachable = connection.reachable;
/** Calls the listener on every change of `serverReachable`; returns the unsubscribe. */
export const onReachableChange = connection.subscribe;

export function useServerReachable(): boolean {
  return useSyncExternalStore(onReachableChange, serverReachable);
}
