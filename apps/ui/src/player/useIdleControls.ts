import { useEffect, useEffectEvent, useRef, useState, type PointerEvent, type RefObject } from "react";
import { isTv } from "@/lib/tv";
import type { Player } from "./types";
import { useHeldPress } from "./useHeldPress";

/** The controls hide this long after the last input while playing (DESIGN.md §8). */
const HIDE_CONTROLS_MS = 3000;

/**
 * Whether the player's controls are hidden because nothing was done for a while (`idle`), and the
 * input that shows them. They stay while paused, while a menu is open (`menuOpen`), over an error
 * (`failed`) and while a press is held on one.
 */
export function useIdleControls({ player, root, videoRef, menuOpen, failed }: { player: Player | null; root: HTMLElement | null; videoRef: RefObject<HTMLVideoElement | null>; menuOpen: boolean; failed: boolean }) {
  const [idle, setIdle] = useState(false);
  /** `pointer`: a mouse or a pen. */
  const lastInput = useRef<"pointer" | "touch" | "key">("pointer");
  /**
   * When the controls' `HIDE_CONTROLS_MS` started (`performance.now()`): the last input, or what
   * else starts them. Outside state, because a mouse on the move writes it by the hundred.
   */
  const activeAt = useRef(0);
  const press = useHeldPress();

  /** Input (not a finger's, which has its tap): the controls show, for `HIDE_CONTROLS_MS` from here. */
  const show = () => {
    activeAt.current = performance.now();
    // Already `false` while they show, which React ignores: a move of the mouse renders nothing.
    setIdle(false);
  };

  // Hide the controls after 3 s without input while playing (DESIGN.md §8). Keyboard and
  // remote focus keeps them up; focus left behind by a mouse click doesn't.
  const hide = () => {
    if (!player || player.paused) return;
    const active = document.activeElement as HTMLElement | null;
    if (active && root && active !== root && root.contains(active)) {
      // On a TV the controls hide with focus on the player, so Left/Right seek again.
      if (isTv()) root.focus({ preventScroll: true });
      else if (lastInput.current !== "key") active.blur();
    }
    setIdle(true);
  };
  const hideWhenIdle = useEffectEvent(hide);

  // Over an error the top bar stays (DESIGN.md §8), also one that comes while the controls are hidden.
  if (failed && idle) setIdle(false);
  // The 3 s also start when the controls appear, when a press held on one ends, when a menu closes
  // or an error is gone, and at every `play`: while paused or starting up there is nothing to hide
  // them for.
  useEffect(() => {
    if (!player || idle || menuOpen || failed || press.held) return;
    let timer: number | undefined;
    // Input meanwhile only moves `activeAt`: what is left of its 3 s is waited for here.
    const check = () => {
      const left = activeAt.current + HIDE_CONTROLS_MS - performance.now();
      if (left > 0) timer = window.setTimeout(check, left);
      else hideWhenIdle();
    };
    const start = () => {
      window.clearTimeout(timer);
      activeAt.current = performance.now();
      check();
    };
    start();
    const offPlay = player.on("play", start);
    return () => {
      offPlay();
      window.clearTimeout(timer);
    };
  }, [player, idle, menuOpen, failed, press.held]);

  useEffect(() => {
    if (!player) return;
    const offs = [player.on("pause", () => setIdle(false)), player.on("ended", () => setIdle(false))];
    return () => offs.forEach((off) => off());
  }, [player]);

  return {
    idle,
    onKeyDown: () => {
      lastInput.current = "key";
      show();
    },
    /** For the player's root. Not for a finger: its tap shows the controls as it ends (`onTap`). Shown as it begins, they'd be under the finger in time to take the click that follows. */
    onPointerMove: (e: PointerEvent) => {
      if (e.pointerType !== "touch") show();
    },
    onPointerDown: (e: PointerEvent) => {
      lastInput.current = e.pointerType === "touch" ? "touch" : "pointer";
      if (e.pointerType !== "touch") show();
      if (e.target !== videoRef.current) press.hold(e.pointerId);
    },
    /** The last input was a finger's. */
    byTouch: () => lastInput.current === "touch",
    /** A finger on the picture shows the controls, or hides them. */
    onTap: () => {
      if (idle) setIdle(false);
      else hide();
    },
  };
}
