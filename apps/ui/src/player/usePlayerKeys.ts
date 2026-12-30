import { useEffect, useEffectEvent } from "react";
import { handlePlayerKey, type PlayerKeyActions } from "@/components/PlayerControls";
import { isSingleKey, useShortcutsEnabled } from "@/lib/shortcuts";
import { arrowDir, closeOverlay, moveFocus } from "@/lib/spatialNav";
import { isTv } from "@/lib/tv";
import { platform } from "@/platform";
import type { Player } from "./types";

/**
 * The remote's D-pad in the player (DESIGN.md §8, §12.4). On a control, arrows move between
 * controls (Left/Right on the scrub bar and volume seek and set them instead). With no control
 * focused, Left/Right seek (`handlePlayerKey`); on a TV, Up/Down bring focus to Play/Pause.
 */
function dpad(e: KeyboardEvent, root: HTMLElement | null): boolean {
  const dir = arrowDir(e.key);
  const target = e.target as HTMLElement;
  if (!dir || !root || e.shiftKey || e.altKey || e.ctrlKey || e.metaKey || target.closest("[role=menu]")) return false;
  if (target !== root && root.contains(target) && target.tabIndex >= 0) {
    if (target.getAttribute("role") === "slider") return false;
    moveFocus(dir, target, root);
    return true;
  }
  if (!isTv() || dir === "left" || dir === "right") return false;
  root.querySelector<HTMLElement>("[data-player-primary]")?.focus();
  return true;
}

/**
 * The player's keys, wherever the focus is. Esc (or a TV remote's Back) dismisses a message, then
 * the info panel, then goes back; in full screen the browser leaves full screen first, and open
 * menus close themselves. Other keys: `handlePlayerKey`.
 */
export function usePlayerKeys({
  player,
  root,
  actions,
  menuOpen,
  onKeyDown,
  onDismissMessage,
  onCloseInfo,
  onToggleInfo,
  onBack,
}: {
  player: Player | null;
  root: HTMLElement | null;
  actions: PlayerKeyActions;
  menuOpen: boolean;
  /** Any key, before it does anything. */
  onKeyDown: () => void;
  /** `null` while there is no message, and no panel, to close. */
  onDismissMessage: (() => void) | null;
  onCloseInfo: (() => void) | null;
  onToggleInfo: () => void;
  onBack: () => void;
}) {
  const singleKeys = useShortcutsEnabled();
  const onKey = useEffectEvent((e: KeyboardEvent) => {
    onKeyDown();
    if (e.defaultPrevented) return;
    // The viewer turned them off (DESIGN.md §10): these keys do nothing here either.
    if (!singleKeys && isSingleKey(e)) return;
    if ((e.key === "i" || e.key === "I") && !e.altKey && !e.ctrlKey && !e.metaKey) {
      e.preventDefault();
      onToggleInfo();
      return;
    }
    // A remote's Back (webOS, Tizen, Backspace) works like Esc, but also closes menus and
    // leaves full screen by leaving the player.
    if (e.key === "Escape" || platform.isBackKey(e)) {
      // A message over the picture closes before anything else.
      if (onDismissMessage) {
        e.preventDefault();
        onDismissMessage();
        return;
      }
      if (onCloseInfo) return onCloseInfo();
      if (menuOpen) {
        if (e.key !== "Escape") {
          e.preventDefault();
          closeOverlay();
        }
        return;
      }
      if (platform.fullscreen.active() && e.key === "Escape") return;
      e.preventDefault();
      onBack();
      return;
    }
    if (dpad(e, root)) {
      e.preventDefault();
      return;
    }
    if (handlePlayerKey(e, player, root, actions)) e.preventDefault();
  });
  useEffect(() => {
    const listener = (e: KeyboardEvent) => onKey(e);
    window.addEventListener("keydown", listener);
    return () => window.removeEventListener("keydown", listener);
  }, []);
}
