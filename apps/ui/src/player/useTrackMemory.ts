import { useRef } from "react";
import { useSaveSeriesTrackPreferences } from "@/api/seriesPlayback";
import type { AudioPreference, SeriesTrackPreferences, SubtitlePreference } from "@/lib/seriesPlayback";

/**
 * The tracks remembered for the series (none are for a movie: `seriesId` is `undefined`). A choice
 * that needs another stream (`restarts`) is saved once the server has started it, so one it has no
 * stream for isn't remembered.
 */
export function useTrackMemory(seriesId: number | undefined, initial: SeriesTrackPreferences | null) {
  const { mutate: save } = useSaveSeriesTrackPreferences(seriesId);
  /** `knowsSubtitle`: a subtitle choice is remembered (`tracks.subtitle` means something). */
  const held = useRef({ tracks: initial ?? { audio: null, subtitle: null }, knowsSubtitle: initial !== null });
  const unsaved = useRef(false);

  const remember = (tracks: SeriesTrackPreferences, restarts: boolean) => {
    held.current = { tracks, knowsSubtitle: true };
    unsaved.current = restarts;
    if (!restarts) save(tracks);
  };

  return {
    subtitle(subtitle: SubtitlePreference | null, restarts: boolean) {
      if (seriesId !== undefined) remember({ ...held.current.tracks, subtitle }, restarts);
    },
    /**
     * One document holds both choices: with no subtitle choice in it yet, the subtitles on screen
     * (`showing`: none, or what the default languages picked) are remembered with the audio, rather
     * than an empty one that would mean Off for the rest of the series.
     */
    audio(audio: AudioPreference, showing: SubtitlePreference | null) {
      const { tracks, knowsSubtitle } = held.current;
      if (seriesId !== undefined) remember({ audio, subtitle: knowsSubtitle ? tracks.subtitle : showing }, true);
    },
    /** The server has started a stream: the tracks chosen for it are remembered from here on. */
    started() {
      if (!unsaved.current) return;
      unsaved.current = false;
      save(held.current.tracks);
    },
    /** What is remembered with the stream that plays, for `goBack`. */
    now: () => held.current,
    /** The choices went back to an earlier stream's, and what is remembered with them. */
    goBack(to: TrackMemory) {
      held.current = to;
      unsaved.current = false;
    },
  };
}

export type TrackMemory = { tracks: SeriesTrackPreferences; knowsSubtitle: boolean };
