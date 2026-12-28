import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { PlaybackFailure } from "@/player/decisions";
import { Button } from "./Button";
import { Disclosure } from "./Disclosure";
import s from "./PlayerFailure.module.css";

/**
 * The message in the middle of the player when playback stops (DESIGN.md §8): what happened in
 * words, one action (Retry, "Try a lower quality" for a video this device can't play, or Reload
 * when the engine's code is gone from the server) and Back, and the technical reason under Details.
 * Where asking again would get the same answer, Back is all there is.
 */
export function PlayerFailure(props: {
  failure: PlaybackFailure;
  /** The container and codecs of what couldn't play, shown under Details where the file is the reason. */
  media: string;
  /** "Try a lower quality" is offered (it hasn't been tried yet, and could help). */
  canTryLower: boolean;
  onRetry: () => void;
  onTryLower: () => void;
  onBack: () => void;
}) {
  const { t } = useTranslation();
  const { failure } = props;
  const words: Record<PlaybackFailure["kind"], { title: string; help?: string }> = {
    unsupported: { title: t("player.cantPlay") },
    server: { title: t("player.cantStart") },
    remoteLimit: { title: t("player.remoteLimit"), help: t("player.remoteLimitHelp") },
    remoteRate: { title: t("player.remoteRate"), help: t("player.remoteRateHelp") },
    conversionOff: { title: t("player.conversionOff"), help: t("player.conversionOffHelp") },
    stopped: { title: t("player.stoppedByAdmin") },
    pausedTimeout: { title: t("player.pausedTooLong") },
    outdated: { title: t("states.outdatedTitle"), help: t("states.outdatedBody") },
    network: { title: t("player.interrupted") },
  };
  const { title, help } = words[failure.kind];
  const ofTheFile = failure.kind === "unsupported" || failure.kind === "conversionOff";

  let action: ReactNode = null;
  if (failure.kind === "outdated")
    action = (
      <Button variant="primary" onClick={() => window.location.reload()} autoFocus>
        {t("common.reload")}
      </Button>
    );
  else if (!ofTheFile)
    action = (
      <Button variant="primary" onClick={props.onRetry} autoFocus>
        {t("common.retry")}
      </Button>
    );
  else if (failure.kind === "unsupported" && props.canTryLower)
    action = (
      <Button variant="primary" onClick={props.onTryLower} autoFocus>
        {t("player.tryLowerQuality")}
      </Button>
    );

  return (
    <div className={s.failure} role="alert">
      <h2 className={s.failureTitle}>{title}</h2>
      {failure.message && (
        <div className={s.failureMessage}>
          <p className={s.failureKicker}>{t("player.messageFrom", { name: failure.message.senderName })}</p>
          <p className={s.failureText}>{failure.message.text}</p>
        </div>
      )}
      {help && <p className={s.failureHelp}>{help}</p>}
      <div className={s.failureActions}>
        {action}
        <Button variant="secondary" onClick={props.onBack} autoFocus={!action}>
          {t("common.back")}
        </Button>
      </div>
      {(ofTheFile || failure.detail) && (
        <Disclosure summary={t("player.details")} size="sm">
          {ofTheFile && <p className={s.failureDetail}>{props.media}</p>}
          {failure.detail && <p className={s.failureDetail}>{failure.detail}</p>}
        </Disclosure>
      )}
    </div>
  );
}
