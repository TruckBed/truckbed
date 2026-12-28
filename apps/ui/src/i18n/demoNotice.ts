import { i18n } from "./index";

/**
 * English strings for the notice a demo's visitor gets on Home. They load with it; the module that
 * uses them imports this one, which merges the strings into the default namespace before the
 * notice renders. Keys are type-checked like the rest (see `i18next.d.ts`).
 */
export const enDemoNotice = {
  demoNotice: {
    title: "Welcome to the demo",
    look: "Have a look around: watch something, open every page, try the server's settings. Changes to the server aren't saved.",
    yours: "Your watch history, playlists and preferences are your own. They're deleted about 24 hours after your last visit, or sooner when the demo is full.",
    kept: "Until then the server also keeps your browser's name and the address you played from.",
    dismiss: "Got it",
  },
} as const;

i18n.addResourceBundle("en", "translation", enDemoNotice, true, false);
