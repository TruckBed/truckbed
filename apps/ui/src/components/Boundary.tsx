import { Component, createElement, lazy, type ReactNode } from "react";
import { useLocation } from "react-router";
import { isChunkError } from "@/lib/chunkErrors";

/** What a deferred piece's import failed with, and how to have the piece imported again. */
const retries = new WeakMap<Error, () => void>();

/**
 * React's `lazy`, for code that is tried again: React keeps a failed import's error for as long as
 * the page is open. Here the piece is imported anew by the first render that asks for it after a
 * `Boundary` has shown what stands in its place.
 */
export function deferred<P extends object>(load: () => Promise<{ default: (props: P) => ReactNode }>): (props: P) => ReactNode {
  const attempt = () => {
    const piece = lazy(() =>
      load().catch((error: unknown) => {
        // Several boundaries can show the one failure: the first of them has it forgotten.
        const forget = () => {
          if (current === piece) current = attempt();
        };
        if (error instanceof Error) retries.set(error, forget);
        throw error;
      }),
    );
    return piece;
  };
  let current = attempt();
  return function Deferred(props: P) {
    return createElement(current, props);
  };
}

type BoundaryProps = {
  /** A new value tries the children again. */
  resetKey?: string;
  /** What shows in the children's place. An error it throws goes on to the next boundary up. */
  fallback: (error: unknown) => ReactNode;
  /** Once `fallback` shows. */
  onFailed?: () => void;
  children: ReactNode;
};

/** The app's one class component: React catches what a render throws only in one (DESIGN.md §18). */
export class Boundary extends Component<BoundaryProps, { failed: { error: unknown } | null }> {
  override state: { failed: { error: unknown } | null } = { failed: null };

  static getDerivedStateFromError(error: unknown) {
    return { failed: { error } };
  }

  override componentDidCatch(error: unknown) {
    if (error instanceof Error) retries.get(error)?.();
    this.props.onFailed?.();
  }

  override componentDidUpdate(before: BoundaryProps) {
    if (this.state.failed && before.resetKey !== this.props.resetKey) this.setState({ failed: null });
  }

  override render() {
    const { failed } = this.state;
    return failed ? this.props.fallback(failed.error) : this.props.children;
  }
}

/**
 * Around a deferred piece the page works without (DESIGN.md §9): where its code couldn't be
 * loaded, `fallback` shows in its place, until the viewer goes to another page, which tries again.
 * Any other error is a page's or the app's to show.
 */
export function Optional({ fallback = null, onFailed, children }: { fallback?: ReactNode; onFailed?: () => void; children: ReactNode }) {
  const missing = (error: unknown) => {
    if (!isChunkError(error)) throw error;
    return fallback;
  };
  return (
    <Boundary resetKey={useLocation().key} fallback={missing} onFailed={onFailed}>
      {children}
    </Boundary>
  );
}
