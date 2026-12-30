import { useEffect, useState } from "react";

/** `pointermove` with no button down: a mouse whose release went elsewhere (a context menu, another window). */
const ENDS = ["pointerup", "pointercancel", "pointermove"] as const;

/** A finger, a mouse button or a pen that went down on a control (`hold` takes the pointer's id), and whether it is still down. */
export function useHeldPress() {
  const [pointer, setPointer] = useState<number | null>(null);
  useEffect(() => {
    if (pointer === null) return;
    const onEnd = (e: PointerEvent) => {
      if (e.pointerId === pointer && (e.type !== "pointermove" || e.buttons === 0)) setPointer(null);
    };
    for (const type of ENDS) window.addEventListener(type, onEnd);
    return () => {
      for (const type of ENDS) window.removeEventListener(type, onEnd);
    };
  }, [pointer]);
  return { held: pointer !== null, hold: setPointer };
}
