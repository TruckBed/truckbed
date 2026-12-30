import { useTranslation } from "react-i18next";
import type { PlayerMessage } from "@/api/playback";
import type { ServerStopping } from "@/api/playerEvents";
import { cx } from "@/lib/cx";
import { Button } from "./Button";
import s from "./PlayerNotices.module.css";

/**
 * Why the server has no stream for a choice: it converts no video, and the choice is subtitles only
 * it can draw, or another quality or sound (`stream`); or it is converting all it can (`busy`).
 */
export type RefusedChoice = "subtitles" | "stream" | "busy";

const REFUSED = {
  subtitles: "player.subtitlesNeedConversion",
  stream: "player.choiceNeedsConversion",
  busy: "errors.unavailable",
} as const satisfies Record<RefusedChoice, string>;

/**
 * What the player shows over the picture while it keeps playing (DESIGN.md §8): the
 * server's notice that it is stopping or restarting, until it answers again; for a few seconds,
 * that the server has no stream for a choice; and messages from someone who
 * manages the server, the oldest first, each until dismissed (Dismiss, or Back/Esc in the player).
 * Nothing takes focus. One live region, always mounted, reads out the first of what shows.
 */
export function PlayerNotices({
  stopping,
  refused,
  messages,
  onDismiss,
}: {
  stopping: ServerStopping | null;
  refused: RefusedChoice | null;
  messages: readonly PlayerMessage[];
  onDismiss: () => void;
}) {
  const { t } = useTranslation();
  const first = messages[0];
  const more = messages.length - 1;
  const stoppingText = stopping && (stopping.message ?? (stopping.restart ? t("player.serverRestarting") : t("player.serverStopping")));
  const refusedText = refused && t(REFUSED[refused]);
  const spoken = stoppingText || refusedText || (first ? t("player.messageAnnounce", { name: first.senderName, text: first.text }) : "");
  return (
    <>
      {(stoppingText || refusedText || first) && (
        <div className={cx(s.notices, refusedText && s.answering)}>
          {stoppingText && (
            <div className={s.notice} data-notice="server">
              {stopping?.message && <p className={s.kicker}>{t("player.fromServer")}</p>}
              <p className={s.text}>{stoppingText}</p>
            </div>
          )}
          {refusedText && (
            <div className={s.notice} data-notice="choice">
              <p className={s.text}>{refusedText}</p>
            </div>
          )}
          {first && (
            <aside className={s.notice} aria-label={t("player.messageFrom", { name: first.senderName })}>
              <p className={s.kicker}>{t("player.messageFrom", { name: first.senderName })}</p>
              <p className={s.text}>{first.text}</p>
              <div className={s.foot}>
                {more > 0 && <span className={s.more}>{t("player.moreMessages", { count: more })}</span>}
                <Button size="sm" onClick={onDismiss}>
                  {t("player.dismissMessage")}
                </Button>
              </div>
            </aside>
          )}
        </div>
      )}
      <div className="visually-hidden" role="status" aria-live="polite">
        {spoken}
      </div>
    </>
  );
}
