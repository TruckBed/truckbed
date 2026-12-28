import { i18n } from "@/i18n";

/** Refusals this close to the one before belong to the same burst. */
const BURST_MS = 1000;
let last = -Infinity;

/**
 * Says in a toast that a demo doesn't save changes (DESIGN.md §6.8): once per burst of refusals,
 * for whichever change it was. `errorText` leaves these refusals to it. The toasts load after the
 * first paint.
 */
export function sayReadOnly() {
  const now = Date.now();
  const burst = now - last < BURST_MS;
  last = now;
  if (burst) return;
  import("@/components/Toast").then(
    ({ toast }) => toast({ title: i18n.t("demo.readOnly"), key: "demo" }),
    () => undefined, // A part of the app is missing, which its own message says.
  );
}
