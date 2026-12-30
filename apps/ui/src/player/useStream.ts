import type { ItemDetail, MediaStream, PlaybackInfo, PlaybackRequest } from "@truckbed/api-client";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { hasCode } from "@/api/client";
import { startPlayback, stopPlayback } from "@/api/playback";
import { pickAudioTrack, pickSubtitleTrack, toAudioPreference, toSubtitlePreference, type SeriesTrackPreferences } from "@/lib/seriesPlayback";
import { useUser } from "@/lib/session";
import { platform } from "@/platform";
import { detectCapabilities, screenHeight } from "@/platform/capabilities";
import { afterConversionOff, afterFullServer, QUALITIES, type PlaybackFailure, type QualityId, type RefusedChoice } from "./decisions";
import type { PlaybackSession } from "./session";
import { burnsIn, engineSubtitles, mediaMetadata, withToken } from "./source";
import type { Player } from "./types";
import { useReconnect } from "./useReconnect";
import { useSubtitles } from "./useSubtitles";
import { useTrackMemory, type TrackMemory } from "./useTrackMemory";

/** What the viewer picked. Audio, quality and burned-in subtitles shape the stream: changing them starts a new session. */
type Choice = {
  audio: number | null;
  quality: QualityId;
  subtitle: string | null;
  /** Draw a text subtitle into the picture (original styling). Image subtitles the engine can't draw are always drawn in (`burnsIn`). */
  burn: boolean;
  forceTranscode: boolean;
  /** Ask for a stream with qualities to switch between: set when Auto gives up on one without (see `StallWatch`). */
  adaptive: boolean;
};

/** What the engine plays, as it was chosen: a choice the server has no stream for goes back to it. */
type Playing = { shape: string; choice: Choice; burning: boolean; burnedMs: number; memory: TrackMemory };

export type PlaybackStream = ReturnType<typeof useStream>;

/**
 * What the player plays: the viewer's choices, the session the server starts for them, and the
 * stream the engine gets. A change of anything that shapes the stream starts a new session where
 * playback is. It also deals with what goes wrong: a start the server refuses, an engine that can't
 * play what it got, and a lost connection (`useReconnect`). `failure` is why playback has stopped.
 */
export function useStream({
  player,
  session,
  item,
  fileId,
  audios,
  hasVideo,
  preferences,
  startMs,
  onRefused,
}: {
  player: Player | null;
  session: PlaybackSession;
  item: ItemDetail;
  /** `undefined`: the title has no file, so nothing is started. */
  fileId: number | undefined;
  audios: MediaStream[];
  hasVideo: boolean;
  /** The tracks remembered for the series as the player opened. */
  preferences: SeriesTrackPreferences | null;
  /** Where the first stream starts. */
  startMs: number;
  /** The server had no stream for a choice: playback goes on as it was. */
  onRefused: (what: RefusedChoice) => void;
}) {
  const { t } = useTranslation();
  const user = useUser();
  // The default languages as playback starts; a change made meanwhile applies to the next title.
  const [languageDefaults] = useState(() => user.languageDefaults ?? null);
  const [choice, setChoice] = useState<Choice>({
    audio: pickAudioTrack(preferences?.audio, audios, languageDefaults),
    quality: "auto",
    subtitle: null,
    burn: false,
    forceTranscode: false,
    adaptive: false,
  });
  const [startAt, setStartAt] = useState(startMs);
  const [attempt, setAttempt] = useState(0);
  const [info, setInfo] = useState<PlaybackInfo | null>(null);
  const [failure, setFailure] = useState<PlaybackFailure | null>(null);
  const memory = useTrackMemory(item.parents.find((p) => p.kind === "series")?.id, preferences);
  const playing = useRef<Playing | null>(null);
  /** The choices went back to the stream that still plays: it isn't started again for them. */
  const keepStream = useRef(false);
  /** The first stream hasn't started yet: its subtitles are still to be picked. */
  const subtitlePending = useRef(true);
  const triedTranscode = useRef(false);
  /** What the engine said of the file it couldn't play, for when the server can't help either. */
  const engineDetail = useRef<string | undefined>(undefined);

  const subtitleTrack = info?.subtitles.find((x) => x.key === choice.subtitle) ?? null;
  const burnKey = subtitleTrack && burnsIn(subtitleTrack, choice.burn) ? subtitleTrack.key : null;

  /** Before a restart: pick up where playback is now, and drop the last failure. */
  const resume = () => {
    if (player && (player.currentTime > 0 || session.reportedAtStart)) setStartAt(player.currentTime * 1000);
    setFailure(null);
  };

  /** Restart the stream at the current position with new choices. */
  const restart = (patch: Partial<Choice>) => {
    resume();
    setChoice((c) => ({ ...c, ...patch }));
  };

  /** Start the stream again where playback is, as it was chosen. */
  const startAgain = () => {
    resume();
    setAttempt((a) => a + 1);
  };

  /** The same, from `ms`. */
  const startFrom = (ms: number) => {
    setFailure(null);
    setStartAt(ms);
    setAttempt((a) => a + 1);
  };

  const connection = useReconnect({ player, failure: failure !== null, onFailure: setFailure, startAgain });
  const subtitles = useSubtitles({ player, track: subtitleTrack, burnKey, onRetime: resume });

  /** What shapes the stream, as one value: a change of any of it is a new start. */
  const shape = JSON.stringify([choice.audio, choice.quality, choice.forceTranscode, choice.adaptive, burnKey, burnKey ? subtitles.burnedMs : 0]);

  /**
   * The server refused a start. One that converts no video (`conversion_off`) leaves the stream
   * that plays as it is, so a choice it has none for goes back and playback goes on. A full one
   * (`unavailable`) has ended that stream, so going back starts it again.
   */
  const startFailed = useEffectEvent((e: unknown) => {
    const before = playing.current;
    const refused = { forced: choice.forceTranscode, playing: before?.shape ?? null, asked: shape };
    const busy = hasCode(e, "unavailable");
    const next = busy ? afterFullServer(refused) : hasCode(e, "conversion_off") ? afterConversionOff({ ...refused, burning: burnKey !== null }) : "fail";
    if (next === "fail") return connection.startFailed(e);
    if (next === "device") {
      connection.clear();
      setFailure({ kind: "unsupported", detail: engineDetail.current, exhausted: true });
      return;
    }
    onRefused(busy ? "busy" : burnKey !== null && !before?.burning ? "subtitles" : "stream");
    if (next === "without-subtitles" || !before) {
      setChoice((c) => ({ ...c, subtitle: null, burn: false }));
      return;
    }
    // An engine that lost its connection meanwhile has stopped: its stream starts again after all.
    keepStream.current = !busy && connection.reconnect === null && !player?.error;
    if (!keepStream.current) startAgain();
    setChoice(before.choice);
    subtitles.goBack(before.burnedMs, before.burning);
    memory.goBack(before.memory);
  });

  /** Asks for a session and gives the engine its stream, unless another start has taken its place by the time it is there. */
  const start = useEffectEvent(async (engine: Player, file: number, replaced: () => boolean) => {
    const quality = QUALITIES.find((q) => q.id === choice.quality) ?? QUALITIES[0];
    const defaultAudio = audios.find((x) => x.isDefault) ?? audios[0];
    const body: PlaybackRequest = {
      fileId: file,
      startMs: Math.max(0, Math.round(startAt)),
      audioStreamIndex: choice.audio !== defaultAudio?.index ? choice.audio : null,
      burnSubtitle: burnKey,
      subtitleOffsetMs: burnKey ? subtitles.burnedMs : 0,
      forceTranscode: choice.forceTranscode,
      adaptive: choice.adaptive,
      preferredMaxHeight: screenHeight(),
      capabilities: { ...detectCapabilities(), maxHeight: quality.maxHeight, maxBitrate: quality.maxBitrate },
      // The stream being replaced gives its transcode slot to this one.
      ...(session.id ? { replacesSession: session.id } : {}),
      // Only a shell's player that can't send the session cookie asks for a token.
      ...(platform.streamToken ? { streamToken: true } : {}),
    };
    session.asked();
    let started: PlaybackInfo;
    try {
      started = await startPlayback(item.id, body);
    } catch (e) {
      if (!replaced()) {
        session.refused();
        startFailed(e);
      }
      return;
    }
    if (replaced()) {
      stopPlayback(started.sessionId);
      return;
    }
    // The session this one replaced (`replacesSession`) is gone: the server carried it on.
    const from = session.started(started.sessionId ?? null, quality.maxHeight, startAt);
    setStartAt(from);
    setInfo(started);
    memory.started();
    let chosen = choice;
    if (subtitlePending.current) {
      subtitlePending.current = false;
      const audioLanguage = audios.find((a) => a.index === choice.audio)?.language;
      const selected = pickSubtitleTrack(preferences?.subtitle, started.subtitles, languageDefaults, audioLanguage);
      const track = started.subtitles.find((x) => x.key === selected.key);
      if (track) {
        // `burn` records only an explicit burn-in of a text track (the menu's "original styling").
        const picked = { subtitle: track.key, burn: track.format === "text" && selected.burn };
        setChoice((c) => ({ ...c, ...picked }));
        if (burnsIn(track, selected.burn)) return;
        chosen = { ...choice, ...picked };
      }
    }
    playing.current = { shape, choice: chosen, burning: burnKey !== null, burnedMs: subtitles.burnedMs, memory: memory.now() };
    const token = started.streamToken;
    session.loading();
    engine.load({
      url: withToken(started.url, token),
      kind: started.mode === "direct" ? "file" : "hls",
      startSec: from / 1000,
      hasVideo,
      subtitles: engineSubtitles(started.subtitles, token),
      metadata: mediaMetadata(item),
    });
  });

  // Start (or restart) a playback session whenever something that shapes the stream changes.
  // Where it starts (`startAt`) is read then; it doesn't cause a start by itself.
  useEffect(() => {
    if (fileId === undefined || !player) return;
    const kept = keepStream.current && playing.current?.shape === shape;
    keepStream.current = false;
    if (kept) return;
    let replaced = false;
    void start(player, fileId, () => replaced);
    return () => {
      replaced = true;
    };
  }, [player, item.id, fileId, shape, attempt]);

  /** The engine stopped: a lost connection, or it couldn't play what it got, which is tried once more with server conversion. */
  const engineFailed = useEffectEvent(() => {
    const e = player?.error;
    if (!e) return;
    if (e.code === "engine-missing") {
      connection.clear();
      setFailure({ kind: "outdated", detail: e.detail });
      return;
    }
    // The stream of a session that has ended gives nothing more. The next play starts a new
    // one, or that is under way.
    if (session.isOver(session.id) && (e.kind === "network" || session.isStarting)) return;
    if (e.kind === "network") return connection.connectionLost(e.detail);
    const detail = e.code === "no-picture" ? t("player.noPicture") : e.detail;
    engineDetail.current = detail;
    if (!triedTranscode.current && info?.mode !== "transcode") {
      triedTranscode.current = true;
      restart({ forceTranscode: true });
      return;
    }
    setFailure({ kind: "unsupported", detail });
  });
  useEffect(() => {
    if (!player) return;
    const offs = [player.on("seeking", () => session.sought(player.currentTime * 1000)), player.on("error", () => engineFailed())];
    return () => offs.forEach((off) => off());
  }, [player, session]);

  // What the device plays changed (a shell's `capabilities` event): restart where playback
  // is, so the server decides again with fresh capabilities. A finished title has no stream to
  // restart: its next play asks with the fresh ones.
  const onCapabilities = useEffectEvent(() => {
    if (!session.isFinished) startAgain();
  });
  useEffect(() => platform.on("capabilities", () => onCapabilities()), []);

  /** Choose a subtitle (`null` = off) and remember it for the series. */
  const selectSubtitle = (key: string | null, burn: boolean) => {
    const track = info?.subtitles.find((x) => x.key === key);
    const willBurn = Boolean(track && burnsIn(track, burn));
    // The stream changes only when burn-in starts, stops or switches track.
    const restarts = willBurn || burnKey !== null;
    memory.subtitle(track ? toSubtitlePreference(track, burn) : null, restarts);
    if (restarts) return restart({ subtitle: key, burn });
    setChoice((c) => ({ ...c, subtitle: key, burn }));
    // The same stream goes on with another subtitle: that is what plays now.
    const now = playing.current;
    if (now) playing.current = { ...now, choice: { ...now.choice, subtitle: key, burn }, memory: memory.now() };
  };

  /** Choose an audio track and remember it for the series. */
  const selectAudio = (index: number) => {
    const track = audios.find((a) => a.index === index);
    const showing = info?.subtitles.find((x) => x.key === choice.subtitle);
    if (track) memory.audio(toAudioPreference(track), showing ? toSubtitlePreference(showing, choice.burn) : null);
    restart({ audio: index });
  };

  return { info, choice, failure, fail: setFailure, connection, subtitles, restart, startAgain, startFrom, selectSubtitle, selectAudio };
}
