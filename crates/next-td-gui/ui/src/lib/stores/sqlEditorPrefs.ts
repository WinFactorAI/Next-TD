import { writable } from 'svelte/store';

// SQL editor appearance prefs: font, size, and whether the editor follows the
// app theme or pins its own contrast. The terminalPrefs persistence shape —
// tauri-plugin-store canonical, localStorage mirror for first paint and for a
// plain browser (Playwright, vite preview). The font presets/sizes are shared
// with the terminal's card: one mono vocabulary, two surfaces.
import { FONT_PRESETS, FONT_SIZES, MIN_FONT_SIZE, MAX_FONT_SIZE } from './terminalPrefs';

const LOCAL_KEY = 'omnyssh-sql-editor-prefs';
const STORE_FILE = 'settings.json';
const STORE_KEY = 'sqlEditorPrefs';

/** The editor's colour scheme: follow the app theme, or pin one contrast. */
export type SqlEditorScheme = 'follow' | 'dark' | 'light';

export const SQL_EDITOR_SCHEMES: readonly SqlEditorScheme[] = ['follow', 'dark', 'light'];

export const DEFAULT_SQL_EDITOR_PREFS = {
  fontFamily: '',
  fontSize: 13,
  colorScheme: 'follow' as SqlEditorScheme
};

export interface SqlEditorPrefs {
  /** '' selects the system default stack (see {@link FONT_PRESETS}). */
  fontFamily: string;
  fontSize: number;
  colorScheme: SqlEditorScheme;
}

/** The CSS family for CodeEditor's `font` prop: preset value → quoted CSS,
 *  '' → undefined (the theme's default stack). */
export function sqlEditorFontCss(prefs: SqlEditorPrefs): string | undefined {
  const face = prefs.fontFamily.trim();
  if (!face) return undefined;
  const preset = FONT_PRESETS.find((p) => p.value === face);
  return preset ? preset.css : face;
}

/** Coerce an untrusted persisted value into valid prefs, per field. */
export function parseSqlEditorPrefs(raw: unknown): SqlEditorPrefs {
  const v = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>;
  const size = typeof v.fontSize === 'number' ? Math.round(v.fontSize) : DEFAULT_SQL_EDITOR_PREFS.fontSize;
  return {
    fontFamily: typeof v.fontFamily === 'string' ? v.fontFamily : '',
    fontSize: Math.min(MAX_FONT_SIZE, Math.max(MIN_FONT_SIZE, size)),
    colorScheme: SQL_EDITOR_SCHEMES.find((s) => s === v.colorScheme) ?? 'follow'
  };
}

function mirroredPrefs(): SqlEditorPrefs {
  try {
    const raw = localStorage.getItem(LOCAL_KEY);
    return parseSqlEditorPrefs(raw ? JSON.parse(raw) : null);
  } catch {
    return parseSqlEditorPrefs(null); // localStorage unavailable or corrupt: defaults.
  }
}

function mirrorLocal(prefs: SqlEditorPrefs): void {
  try {
    localStorage.setItem(LOCAL_KEY, JSON.stringify(prefs));
  } catch {
    // localStorage unavailable (hardened webview): the store copy is canonical.
  }
}

async function persistStore(prefs: SqlEditorPrefs): Promise<void> {
  try {
    const { load } = await import('@tauri-apps/plugin-store');
    const store = await load(STORE_FILE);
    await store.set(STORE_KEY, prefs);
    await store.save();
  } catch {
    // Not under Tauri (tests, vite preview): the localStorage mirror suffices.
  }
}

function createSqlEditorPrefs() {
  const initial = mirroredPrefs();
  const { subscribe, set: setStore } = writable<SqlEditorPrefs>(initial);
  let current = initial;
  let interacted = false;

  // `user` marks a deliberate change: it writes the canonical store and
  // blocks a late hydrate from reverting it.
  function apply(prefs: SqlEditorPrefs, user: boolean): void {
    current = prefs;
    setStore(prefs);
    mirrorLocal(prefs);
    if (user) {
      interacted = true;
      void persistStore(prefs);
    }
  }

  return {
    subscribe,
    setFontFamily: (fontFamily: string) => apply({ ...current, fontFamily }, true),
    setFontSize: (fontSize: number) => apply({ ...current, fontSize }, true),
    setColorScheme: (colorScheme: SqlEditorScheme) => apply({ ...current, colorScheme }, true),
    /** Reconcile with the canonical tauri-plugin-store value (called from the layout's onMount). */
    async hydrate(): Promise<void> {
      try {
        const { load } = await import('@tauri-apps/plugin-store');
        const store = await load(STORE_FILE);
        const saved = await store.get<unknown>(STORE_KEY);
        if (!interacted && saved !== undefined) apply(parseSqlEditorPrefs(saved), false);
      } catch {
        // Store unreachable: keep the mirrored value.
      }
    }
  };
}

export const sqlEditorPrefs = createSqlEditorPrefs();
