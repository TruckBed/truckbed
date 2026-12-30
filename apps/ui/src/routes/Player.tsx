import type { ItemDetail } from "@truckbed/api-client";
import { ArrowLeft, Cast, Info } from "lucide-react";
import { useEffect, useEffectEvent, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useLocation, useNavigate, useSearchParams } from "react-router";
import { isApiError } from "@/api/client";
import type { PlayerMessage } from "@/api/playback";
import { usePlayerEvents } from "@/api/playerEvents";
import { usePlaylist } from "@/api/playlists";
import { useItemToPlay, usePreferences } from "@/api/queries";
import { useNextEpisode, useSeriesTrackPreferences } from "@/api/seriesPlayback";
import { NextEpisodePrompt } from "@/components/NextEpisodePrompt";
import type { SeriesTrackPreferences } from "@/lib/seriesPlayback";
import { IconButton } from "@/components/Button";
import { PlaybackInfoOverlay } from "@/components/PlaybackInfoOverlay";
import { PlayerFailure } from "@/components/PlayerFailure";
import { AudioMenu, QualityMenu, SubtitlesMenu } from "@/components/PlayerMenus";
import { PlayerNotices } from "@/components/PlayerNotices";
import { PlayerControls, togglePlay, type PlayerKeyActions } from "@/components/PlayerControls";
import { PortalContainer } from "@/components/portal";
import { ErrorState, NotFound } from "@/components/States";
import { cx } from "@/lib/cx";
import { codecName, containerName, episodeLabel, joinMeta } from "@/lib/format";
import { usePageTitle } from "@/lib/pageTitle";
import { queueMessages } from "@/lib/playerMessages";
import { useUser } from "@/lib/session";
import { useShortcutsEnabled } from "@/lib/shortcuts";
import { bestVersion } from "@/lib/versions";
import { platform } from "@/platform";
import type { PlayerLevel } from "@/player";
import type { RefusedChoice } from "@/player/decisions";
import { PlaybackSession } from "@/player/session";
import { StallWatch } from "@/player/stalls";
import { useCastAvailable, usePlayerEngine } from "@/player/useEngine";
import { useIdleControls } from "@/player/useIdleControls";
import { usePlayerKeys } from "@/player/usePlayerKeys";
import { RECONNECT_ATTEMPTS } from "@/player/useReconnect";
import { useRenditions } from "@/player/useRenditions";
import { useReports } from "@/player/useReports";
import { useSessionEnd } from "@/player/useSessionEnd";
import { useStream } from "@/player/useStream";
import { PlayerScreen, PlayerWaiting } from "./PlayerWaiting";
import s from "./Player.module.css";

/** How long the player says that a choice isn't available, as long as an error toast shows (DESIGN.md §6.8). */
const REFUSED_CHOICE_MS = 8000;

const NO_LEVELS: readonly PlayerLevel[] = [];

export default function Player({ id }: { id: number }) {
  const navigate = useNavigate();
  const item = useItemToPlay(id);
  // "default" is the first page of this visit (React Router): a /play link opened from
  // outside has nothing in the app to go back to, whatever the tab's history holds.
  const { key } = useLocation();
  const back = () => {
    if (key !== "default") void navigate(-1);
    else void navigate(`/item/${id}`, { replace: true });
  };
  if (item.error && !item.data)
    return (
      <PlayerScreen onBack={back}>
        {isApiError(item.error, 404) ? <NotFound /> : <ErrorState error={item.error} onRetry={() => void item.refetch()} page />}
      </PlayerScreen>
    );
  if (!item.data) return <PlayerWaiting onBack={back} />;
  return <PlayerSetup key={id} item={item.data} onBack={back} />;
}

/** Loads what the viewer chose for this series before the player picks its first tracks. */
function PlayerSetup({ item, onBack }: { item: ItemDetail; onBack: () => void }) {
  const series = item.parents.find((p) => p.kind === "series");
  const prefs = useSeriesTrackPreferences(series?.id);
  if (series && prefs.isPending) return <PlayerWaiting heading={item.kind === "episode" ? series.title : item.title} onBack={onBack} />;
  return <PlayerView item={item} onBack={onBack} initialPreferences={prefs.data?.preferences ?? null} />;
}

function PlayerView({ item, onBack, initialPreferences }: { item: ItemDetail; onBack: () => void; initialPreferences: SeriesTrackPreferences | null }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const videoRef = useRef<HTMLVideoElement>(null);
  /** The engine (`@/player`): the browser's, or a shell's native player, and what it plays. */
  const { player, stream: engine } = usePlayerEngine(videoRef);
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const { levels, height: levelHeight } = engine;
  /** Renditions to choose between: a single one is nothing to switch to. */
  const ladder = levels.length > 1 ? levels : NO_LEVELS;
  /** The playback the server has for this screen. */
  const [session] = useState(() => new PlaybackSession());
  const [showPlaybackInfo, setShowPlaybackInfo] = useState(false);
  const [params] = useSearchParams();
  const user = useUser();
  // Playing from a playlist (`?playlist=`): the player holds it as its queue, and the queue's
  // next entry is what comes next, not the series' next episode (docs/decisions.md#playlists).
  // At the playlist's end nothing comes next.
  const queueId = Number(params.get("playlist"));
  const inQueue = Number.isInteger(queueId) && queueId > 0 && user.playlists;
  const queue = usePlaylist(inQueue ? queueId : undefined).data;
  const queueAt = queue?.entries.findIndex((e) => e.item.id === item.id) ?? -1;
  const queueNext = queueAt >= 0 ? (queue?.entries[queueAt + 1] ?? null) : null;
  const seriesNext = useNextEpisode(item.kind === "episode" && !inQueue ? item.id : undefined).data?.episode ?? null;
  const next = inQueue ? (queueNext?.item ?? null) : seriesNext;
  const userPreferences = usePreferences();
  const [promptCancelled, setPromptCancelled] = useState(false);

  // `?file=` picks a version (details page "Play ▾"); otherwise the best for this device.
  const wantedFile = Number(params.get("file"));
  const file = item.files.find((f) => f.id === wantedFile) ?? bestVersion(item.files);
  const audios = file?.streams.filter((x) => x.kind === "audio") ?? [];
  const videoStream = file?.streams.find((x) => x.kind === "video");
  const tParam = params.get("t");
  const initialMs = tParam !== null && !Number.isNaN(Number(tParam)) ? Number(tParam) * 1000 : item.userData.played ? 0 : item.userData.positionMs;
  const durationMs = file?.durationMs ?? item.runtimeMs ?? null;

  const [menuOpen, setMenuOpen] = useState(false);
  /** Messages for the viewer, oldest first, until dismissed. */
  const [messages, setMessages] = useState<readonly PlayerMessage[]>([]);
  const dismissMessage = () => setMessages((m) => m.slice(1));
  /** What the server just had no stream for, said over the picture for `REFUSED_CHOICE_MS`. */
  const [refusedChoice, setRefusedChoice] = useState<{ what: RefusedChoice } | null>(null);
  useEffect(() => {
    if (!refusedChoice) return;
    const timer = window.setTimeout(() => setRefusedChoice(null), REFUSED_CHOICE_MS);
    return () => window.clearTimeout(timer);
  }, [refusedChoice]);

  const stream = useStream({
    player,
    session,
    item,
    fileId: file?.id,
    audios,
    hasVideo: Boolean(videoStream),
    preferences: initialPreferences,
    startMs: initialMs,
    onRefused: (what) => setRefusedChoice({ what }),
  });
  const { info, choice, failure, connection, subtitles } = stream;
  /** The rendition that's playing, as the server describes it: how it is made, and how fast. */
  const rendition = useRenditions({ player, session, sessionId: info?.sessionId, levels, height: levelHeight });
  const { ended, onOver, onFinished } = useSessionEnd({ player, session, stream });
  const { stopping, messages: messagesWaiting } = usePlayerEvents(user.id);
  useReports({
    player,
    session,
    itemId: item.id,
    durationMs,
    messagesWaiting,
    onMessages: (arrived) => setMessages((held) => queueMessages(held, arrived)),
    onOver,
    onFinished,
  });

  const season = item.parents.find((p) => p.kind === "season");
  const series = item.parents.find((p) => p.kind === "series");
  const heading = item.kind === "episode" && series ? series.title : item.title;
  const subheading =
    item.kind === "episode" ? joinMeta([episodeLabel(season?.indexNumber, item.indexNumber, item.indexNumberEnd), item.title]) : item.year ? String(item.year) : "";
  usePageTitle(heading);

  const castAvailable = useCastAvailable(player, info?.url ?? null);

  // A native picture under a transparent page: everything behind the player screen goes
  // transparent too while it's open (`Player.surface`).
  const underPage = player?.surface === "under-page";
  useEffect(() => {
    if (!underPage) return;
    const html = document.documentElement;
    html.setAttribute("data-player-surface", "under-page");
    return () => html.removeAttribute("data-player-surface");
  }, [underPage]);

  // Picture-in-picture hint for the shell: while a source with a picture plays.
  const [playing, setPlaying] = useState(false);
  useEffect(() => {
    if (!player) return;
    const update = () => setPlaying(!player.paused && !player.ended && !player.error);
    update();
    const offs = (["play", "pause", "ended", "error", "state"] as const).map((e) => player.on(e, update));
    return () => offs.forEach((off) => off());
  }, [player]);
  const pipEligible = playing && Boolean(videoStream) && !failure;
  const pipSent = useRef(false);
  useEffect(() => {
    if (pipEligible === pipSent.current) return;
    pipSent.current = pipEligible;
    platform.pipHint(pipEligible);
  }, [pipEligible]);
  useEffect(
    () => () => {
      if (pipSent.current) platform.pipHint(false);
      pipSent.current = false;
    },
    [],
  );

  // Auto on a stream with nothing to switch down to (the original file, or a copy with no
  // renditions under it): if it keeps running out of buffer, move to a stream with lower
  // renditions at the same position, once per playback. From there Auto adapts as usual.
  const watchStalls = Boolean(info && info.mode !== "transcode" && ladder.length === 0 && choice.quality === "auto" && !choice.adaptive && !failure);
  const goAdaptive = useEffectEvent(() => stream.restart({ adaptive: true }));
  useEffect(() => {
    if (!watchStalls || !player) return;
    const watch = new StallWatch();
    let done = false;
    const verdict = (tooMuch: boolean) => {
      if (!tooMuch || done) return;
      done = true;
      goAdaptive();
    };
    const offs = [
      player.on("state", () => verdict(watch.update({ loading: player.loading, paused: player.paused }, Date.now()))),
      player.on("seeking", () => watch.seek()),
    ];
    const timer = window.setInterval(() => verdict(watch.tick(Date.now())), 500);
    return () => {
      offs.forEach((off) => off());
      window.clearInterval(timer);
    };
  }, [watchStalls, player, info?.url]);

  // The hooks above follow the engine by themselves; this is what is left for the screen.
  useEffect(() => {
    if (!player) return;
    const offs = [
      player.on("play", () => setPromptCancelled(false)),
      player.on("refused", () => setRefusedChoice({ what: "busy" })),
    ];
    return () => offs.forEach((off) => off());
  }, [player]);

  const controls = useIdleControls({ player, root, videoRef, menuOpen, failed: failure !== null });
  const { idle } = controls;
  // A native engine lifts its subtitles clear of the controls while they show.
  const controlsVisible = !idle && !failure;
  useEffect(() => player?.setControlsVisible?.(controlsVisible), [player, controlsVisible]);

  const goNext = () => {
    if (next) void navigate(`/play/${next.id}?t=0${inQueue ? `&playlist=${queueId}` : ""}`, { replace: true });
  };
  // The next episode may open the next season; its season number is only known if it's this one.
  // A queue's entry says its series and season itself.
  const nextLabel = queueNext
    ? queueNext.item.kind === "episode"
      ? joinMeta([queueNext.seriesTitle, episodeLabel(queueNext.seasonNumber, queueNext.item.indexNumber, queueNext.item.indexNumberEnd), queueNext.item.title])
      : queueNext.item.title
    : next
      ? joinMeta([episodeLabel(next.parentId === season?.id ? season?.indexNumber : undefined, next.indexNumber, next.indexNumberEnd), next.title])
      : "";

  const keyActions: PlayerKeyActions = {
    cycleSubtitles: () => {
      const keys = [null, ...(info?.subtitles.map((x) => x.key) ?? [])];
      const at = keys.indexOf(choice.subtitle);
      stream.selectSubtitle(keys[(at + 1) % keys.length] ?? null, false);
    },
    cycleAudio: () => {
      if (audios.length < 2) return;
      const at = audios.findIndex((a) => a.index === choice.audio);
      stream.selectAudio(audios[(at + 1) % audios.length]!.index);
    },
    next: goNext,
    chapters: info?.chapters ?? file?.chapters ?? [],
  };

  const singleKeys = useShortcutsEnabled();
  usePlayerKeys({
    player,
    root,
    actions: keyActions,
    menuOpen,
    onKeyDown: controls.onKeyDown,
    onDismissMessage: messages.length > 0 ? dismissMessage : null,
    onCloseInfo: showPlaybackInfo ? () => setShowPlaybackInfo(false) : null,
    onToggleInfo: () => setShowPlaybackInfo((v) => !v),
    onBack,
  });

  const topBar = (
    <div className={s.top}>
      <IconButton icon={ArrowLeft} label={t("common.back")} onClick={onBack} variant="overlay" size="lg" />
      <div className={s.titles}>
        <h1 className={s.title}>{heading}</h1>
        {subheading && <span className={s.subtitle}>{subheading}</span>}
      </div>
      {castAvailable && (
        <IconButton icon={Cast} label={t("player.cast")} onClick={() => player?.cast?.prompt()} variant="overlay" size="lg" />
      )}
      <IconButton icon={Info} label={t("player.playbackInfo")} pressed={showPlaybackInfo} onClick={() => setShowPlaybackInfo((v) => !v)} variant="overlay" size="lg" aria-keyshortcuts={singleKeys ? "I" : undefined} />
    </div>
  );

  const subtitlesMenu = (trigger: ReactNode) => (
    <SubtitlesMenu
      trigger={trigger}
      onOpenChange={setMenuOpen}
      tracks={info?.subtitles ?? []}
      subtitle={choice.subtitle}
      burn={choice.burn}
      onSelect={stream.selectSubtitle}
      canTime={subtitles.canTime}
      offsetMs={subtitles.offsetMs}
      onOffsetChange={subtitles.setOffsetMs}
    />
  );
  const audioMenu = (trigger: ReactNode) => (
    <AudioMenu trigger={trigger} onOpenChange={setMenuOpen} audios={audios} value={choice.audio} onSelect={stream.selectAudio} />
  );
  const qualityMenu = (trigger: ReactNode) => (
    <QualityMenu
      trigger={trigger}
      onOpenChange={setMenuOpen}
      ladder={ladder}
      level={engine.level}
      quality={choice.quality}
      levelHeight={levelHeight}
      info={info}
      rendition={rendition}
      sourceHeight={videoStream?.height}
      onLevel={(index) => player?.setLevel(index)}
      onRestart={(quality) => stream.restart({ quality })}
    />
  );

  if (!file)
    return (
      <div className={s.message}>
        {topBar}
        <ErrorState error={undefined} title={t("player.nothingToPlay")} />
      </div>
    );

  return (
    <PortalContainer.Provider value={root}>
      <div
        ref={setRoot}
        className={cx(s.player, idle && s.idle, underPage && s.underPage)}
        // Over video: dark whatever the theme (styles/themes.css).
        data-on-media=""
        // Its keys are its own (`usePlayerKeys`); the app's remote navigation stays out.
        data-nav-manual=""
        tabIndex={-1}
        onPointerMove={controls.onPointerMove}
        onPointerDown={controls.onPointerDown}
      >
        {/* The engine adds caption <track>s per session (`@/player/web.ts`); the rule can't see them. */}
        {/* eslint-disable-next-line jsx-a11y/media-has-caption */}
        <video
          ref={videoRef}
          className={s.video}
          data-cue-size={userPreferences.data?.subtitleSize ?? "medium"}
          data-cue-box={userPreferences.data?.subtitleBackground === false ? "off" : "on"}
          data-cue-color={userPreferences.data?.subtitleColor ?? "white"}
          data-cue-edge={userPreferences.data?.subtitleEdge ?? "outline"}
          autoPlay
          playsInline
          preload="auto"
          // Playing and pausing is the button's for a finger. A mouse or pen moves over the picture,
          // so its click has a use of its own.
          onClick={() => {
            if (controls.byTouch()) controls.onTap();
            else togglePlay(player);
          }}
          onDoubleClick={() => {
            if (!controls.byTouch()) platform.fullscreen.toggle(root);
          }}
        />
        {topBar}
        <PlayerNotices stopping={stopping} refused={refusedChoice?.what ?? null} messages={messages} onDismiss={dismissMessage} />
        {!failure && (
          <PlayerControls
            hidden={idle}
            player={player}
            root={root}
            durationMs={durationMs}
            chapters={info?.chapters ?? file.chapters ?? []}
            subtitlesOn={Boolean(choice.subtitle)}
            reconnecting={connection.reconnect && !failure ? { attempt: connection.reconnect, total: RECONNECT_ATTEMPTS } : null}
            subtitlesMenu={subtitlesMenu}
            audioMenu={audioMenu}
            qualityMenu={qualityMenu}
            next={next ? { label: nextLabel, onPlay: goNext, highlight: ended, queue: inQueue } : null}
          />
        )}
        {showPlaybackInfo && info && player && (
          <PlaybackInfoOverlay
            player={player}
            info={info}
            file={file}
            videoStream={videoStream}
            engine={engine.engine}
            levels={levels}
            levelHeight={levelHeight}
            rendition={rendition}
          />
        )}
        {failure && (
          <PlayerFailure
            failure={failure}
            media={joinMeta([containerName(file.container), videoStream && codecName(videoStream.codec), codecName(audios.find((a) => a.index === choice.audio)?.codec)])}
            canTryLower={choice.quality !== "480" && !failure.exhausted}
            onRetry={stream.startAgain}
            onTryLower={() => stream.restart({ quality: "480", forceTranscode: true })}
            onBack={onBack}
          />
        )}
        {ended && next && !promptCancelled && (
          <NextEpisodePrompt
            episode={next}
            label={nextLabel}
            autoplayNext={userPreferences.data?.autoplayNext ?? false}
            queue={inQueue}
            onPlay={goNext}
            onCancel={() => setPromptCancelled(true)}
          />
        )}
      </div>
    </PortalContainer.Provider>
  );
}
