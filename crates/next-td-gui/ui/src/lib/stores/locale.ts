import { writable } from 'svelte/store';

// The app-side source of truth for the UI language. Flipping it swaps `lang` on
// the document root — every dictionary lookup in `i18n/index.ts` follows — then
// persists the choice (tauri-plugin-store canonical + localStorage mirror for
// the no-FOUC boot). First launch has no preference yet and follows the OS.
export type Locale = 'en' | 'zh-CN';

const LOCAL_KEY = 'next-td-locale';
const STORE_FILE = 'settings.json';
const STORE_KEY = 'locale';

/** The preference the app.html no-FOUC script may have painted, falling back to
 *  the OS language, then English. Synchronous, so the first frame is settled. */
function initialLocale(): Locale {
  if (typeof localStorage !== 'undefined') {
    try {
      const saved = localStorage.getItem(LOCAL_KEY);
      if (saved === 'en' || saved === 'zh-CN') return saved;
    } catch {
      // localStorage unavailable (hardened webview): fall through to detection.
    }
  }
  if (typeof navigator !== 'undefined' && /^zh\b/i.test(navigator.language)) {
    return 'zh-CN';
  }
  return 'en';
}

function reflectAttribute(locale: Locale): void {
  if (typeof document !== 'undefined') {
    document.documentElement.lang = locale;
  }
}

function mirrorLocal(locale: Locale): void {
  try {
    localStorage.setItem(LOCAL_KEY, locale);
  } catch {
    // localStorage unavailable (hardened webview): the store copy is canonical.
  }
}

async function persistStore(locale: Locale): Promise<void> {
  try {
    const { load } = await import('@tauri-apps/plugin-store');
    const store = await load(STORE_FILE);
    await store.set(STORE_KEY, locale);
    await store.save();
  } catch {
    // Not under Tauri (tests, vite preview): the localStorage mirror suffices.
  }
}

function createLocale() {
  const initial = initialLocale();
  const { subscribe, set: setStore } = writable<Locale>(initial);
  let current = initial;
  let interacted = false;

  // `user` marks a deliberate flip: it writes the canonical store and blocks a
  // late hydrate from reverting it. localStorage is mirrored either way, so the
  // no-FOUC boot always reads the true locale next launch — even after hydrate
  // corrected a stale/evicted mirror.
  function apply(locale: Locale, user: boolean): void {
    current = locale;
    reflectAttribute(locale);
    setStore(locale);
    mirrorLocal(locale);
    if (user) {
      interacted = true;
      void persistStore(locale);
    }
  }

  return {
    subscribe,
    set: (locale: Locale) => apply(locale, true),
    /** Reconcile with the canonical tauri-plugin-store value once the Tauri API is
     *  reachable (called from the layout's onMount). */
    async hydrate(): Promise<void> {
      try {
        const { load } = await import('@tauri-apps/plugin-store');
        const store = await load(STORE_FILE);
        const saved = await store.get<Locale>(STORE_KEY);
        // Skip if the user already chose during the async load (no clobber).
        if (!interacted && (saved === 'en' || saved === 'zh-CN')) apply(saved, false);
      } catch {
        // Store unreachable: keep the detected/localStorage locale.
      }
    }
  };
}

export const locale = createLocale();
