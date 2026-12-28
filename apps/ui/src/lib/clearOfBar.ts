import { useLayoutEffect, type RefObject } from "react";
import { afterPress } from "./afterPress";
import { reduced } from "./spatialNav";
import { isTv } from "./tv";

/**
 * A sticky bar never covers the control that has the focus (DESIGN.md §13). While `shown`, the
 * focused control of `form`, with its error, stays above `bar`, stuck to the bottom of the window:
 * when the focus moves to it, when the bar appears, and when the bar or the form grows. A press
 * that moves the focus is over first.
 *
 * The bar's height is measured here, as `--save-bar-h` on the root: the form's controls have a
 * scroll margin of it, and a phone's toasts stand on it (`Toast.module.css`). For the controls it
 * isn't enough alone: nothing scrolls when the bar grows, a press on a control doesn't
 * scroll to it, and for a text area the browser only brings the caret into view.
 */
export function useClearOfBar(form: RefObject<HTMLElement | null>, bar: RefObject<HTMLElement | null>, shown: boolean) {
  useLayoutEffect(() => {
    const around = form.current;
    const cover = bar.current;
    if (!shown || !around || !cover) return;
    const clear = () => {
      const at = document.activeElement;
      if (!at || !around.contains(at) || cover.contains(at)) return;
      const error = at.getAttribute("aria-invalid") === "true" ? document.getElementById(at.getAttribute("aria-describedby") ?? "") : null;
      const end = error ?? at;
      if (end.getBoundingClientRect().bottom <= cover.getBoundingClientRect().top) return;
      // At once, like the browser's own scroll to what Tab reaches, which finds nothing left to do.
      // On a TV the remote's scroll goes on from here, smoothly.
      end.scrollIntoView({ block: "nearest", inline: "nearest", behavior: isTv() && !reduced() ? "smooth" : "auto" });
    };
    const focused = () => afterPress(clear);
    const root = document.documentElement.style;
    const resized = new ResizeObserver(() => {
      root.setProperty("--save-bar-h", `${cover.offsetHeight}px`);
      afterPress(clear);
    });
    resized.observe(cover);
    resized.observe(around);
    around.addEventListener("focusin", focused);
    return () => {
      resized.disconnect();
      around.removeEventListener("focusin", focused);
      root.removeProperty("--save-bar-h");
    };
  }, [form, bar, shown]);
}
