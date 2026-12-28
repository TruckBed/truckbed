import { useId } from "react";
import { useTranslation } from "react-i18next";
import { usePreferences, useUpdatePreferences } from "@/api/queries";
import { useUser } from "@/lib/session";
import { Button } from "./Button";
import s from "./DemoNotice.module.css";
import { Notice } from "./Notice";
import "@/i18n/demoNotice";

/**
 * On Home, once for each visitor of a demo (DESIGN.md §2.4): what a demo is, that changes to the
 * server aren't saved, and what is kept about them and for how long. That it was closed is a panel
 * state in the visitor's own preferences, so it stays closed on every device they sign in on and
 * goes with their account. Nothing shows until those are in.
 */
export function DemoNotice() {
  const { t } = useTranslation();
  const titleId = useId();
  const { visitor } = useUser();
  const preferences = usePreferences().data;
  const { update } = useUpdatePreferences();
  if (!visitor || !preferences || preferences.disclosure.demoNotice === false) return null;
  return (
    <section className={s.place} aria-labelledby={titleId}>
      <Notice className={s.notice}>
        <h2 id={titleId} className={s.title}>
          {t("demoNotice.title")}
        </h2>
        <p>{t("demoNotice.look")}</p>
        <p>{t("demoNotice.yours")}</p>
        <p>{t("demoNotice.kept")}</p>
        <Button className={s.dismiss} onClick={() => update((p) => ({ ...p, disclosure: { ...p.disclosure, demoNotice: false } }))}>
          {t("demoNotice.dismiss")}
        </Button>
      </Notice>
    </section>
  );
}
