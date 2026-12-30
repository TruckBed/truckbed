import { playbackState, reportIsNews, reportsAtStart, type SentReport } from "./decisions";
import type { Player } from "./types";

/**
 * The playback the server has for the player screen: its session, the start that is out, what was
 * reported of it and how it ended. Nothing is drawn from it, so it is no React state. Like the
 * engine it is one object for as long as the screen is open, and changes through its methods.
 */
export class PlaybackSession {
  private current: string | null = null;
  /** The height cap a session was started with (a quality pick), if any. */
  private cap: { id: string | null; maxHeight: number | null } = { id: null, maxHeight: null };
  /** A playback request is out: the session is about to change. */
  private starting = false;
  /** Where the viewer went (ms) while that request was out: the new stream starts there. */
  private soughtMs: number | null = null;
  private startMs = 0;
  /** The engine has the current stream's start position: before that its position says nothing. */
  private ready = false;
  /** The last report sent, so events that change nothing don't send it again. */
  private lastSent: SentReport = { positionMs: -1, state: null };
  /** The last report sent, of this stream or one before it, said paused (`reportsAtStart`). */
  private saidPaused = false;
  /** The session that has ended, once acted on. */
  private over: string | null = null;
  /** The session that ended because its title had finished: nothing more is said of it. */
  private finished: string | null = null;
  /** The session that ended while paused or finished: the next play carries on in a new one. */
  private carriesOn: string | null = null;

  /** `null` before the first start is answered, and once the player has closed. */
  get id(): string | null {
    return this.current;
  }

  get isStarting(): boolean {
    return this.starting;
  }

  /** A start is asked for. */
  asked() {
    this.starting = true;
    this.soughtMs = null;
  }

  /** The start that was out failed. */
  refused() {
    this.starting = false;
  }

  /** The server has started session `id`, which takes the place of the one before. Returns where its stream starts (ms). */
  started(id: string | null, maxHeight: number | null, startMs: number): number {
    this.starting = false;
    this.current = id;
    this.cap = { id, maxHeight };
    this.startMs = this.soughtMs ?? startMs;
    return this.startMs;
  }

  /** The height cap session `id` was started with: the viewer's choice runs ahead of it during a restart. */
  capOf(id: string): number | null {
    return this.cap.id === id ? this.cap.maxHeight : null;
  }

  /** The engine is given the session's stream. */
  loading() {
    this.ready = false;
  }

  /** The engine has the stream. Its start position is where watching already was: only a move away from it is news. */
  loaded() {
    this.ready = true;
    this.lastSent = { positionMs: this.startMs, state: null };
  }

  /** The viewer went to `ms`. */
  sought(ms: number) {
    if (this.starting) this.soughtMs = ms;
  }

  /** The player closes: an answer that comes later has nothing left to act on. */
  close() {
    this.current = null;
  }

  /**
   * The report to send of the engine as it is now, or `null` for none. `always`: also at an
   * unchanged position; else one that says nothing new is left out. A finished title is reported at
   * its full length. Before the stream is ready the engine's position isn't the playback's: sending
   * it could replace the position to resume at.
   */
  report(player: Player, knownDurationMs: number | null, always: boolean) {
    if (!this.ready || this.isFinished) return null;
    const durationMs = knownDurationMs ?? (player.duration ? Math.round(player.duration * 1000) : null);
    const positionMs = player.ended && durationMs ? durationMs : Math.round(player.currentTime * 1000);
    if (positionMs <= 0 && !reportsAtStart(player, this.saidPaused)) return null;
    const state = playbackState(player);
    if (!always && !reportIsNews(this.lastSent, positionMs, state)) return null;
    this.lastSent = { positionMs, state };
    this.saidPaused = state === "paused";
    return { sessionId: this.current, positionMs, durationMs, state };
  }

  /** The last report was of 0:00. An engine without a stream is there as well, so that counts as a position only once it was reported. */
  get reportedAtStart(): boolean {
    return this.lastSent.state !== null && this.lastSent.positionMs === 0;
  }

  /** The server says session `id` has ended. True once per session, and only for the one that plays: a start that is out brings a new one by itself. */
  heardOver(id: string): boolean {
    if (id !== this.current || this.over === id || this.starting) return false;
    this.over = id;
    return true;
  }

  /** Session `id` has ended, as far as the player has heard. */
  isOver(id: string | null): boolean {
    return id !== null && this.over === id;
  }

  /** The title of session `id` has finished, and the server has its last report. False when the session isn't the one that plays, or is being replaced. */
  finish(id: string): boolean {
    if (id !== this.current || this.starting) return false;
    this.finished = this.over = this.carriesOn = id;
    return true;
  }

  /** The session has ended because its title had finished. */
  get isFinished(): boolean {
    return this.current !== null && this.finished === this.current;
  }

  /** The session has ended while nothing played: the next play starts a new one. */
  carryOnAtPlay() {
    this.carriesOn = this.current;
  }

  /** It plays again: whether that starts the new session. True once. */
  takeCarryOn(): boolean {
    const due = this.carriesOn !== null && this.carriesOn === this.current && !this.starting;
    this.carriesOn = null;
    return due;
  }
}
