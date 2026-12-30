import { writable } from 'svelte/store';

// Terminal appearance prefs: font, size and whether the terminal follows the
// app theme or pins its own colors. Persisted like every other pref:
// tauri-plugin-store canonical, localStorage mirror for first paint and for a
// plain browser (Playwright, vite preview).
const LOCAL_KEY = 'next-td-terminal-prefs';
const STORE_FILE = 'settings.json';
const STORE_KEY = 'terminalPrefs';

/** The system default stack — also the value `fontFamily: ''` selects. It
 *  names the generic `monospace` ahead of the patched families below, so on a
 *  Linux desktop a Nerd Font never becomes the terminal's Latin face; the
 *  per-character fallback still reaches them for PUA icon glyphs. */
export const SYSTEM_MONO = 'ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace';

/** The Nerd Font tail every chosen font keeps: per-character fallback
 *  continues past a generic family, so icon glyphs still resolve. Within the
 *  tail the single-width `Mono` twins come first — Nerd Fonts v3 ships icons
 *  at double width in the bare family and one cell wide in its `Mono` twin. */
export const NERD_TAIL =
  '"Symbols Nerd Font Mono", "Symbols Nerd Font", "MesloLGS NF", ' +
  '"JetBrainsMono Nerd Font Mono", "JetBrainsMono Nerd Font", ' +
  '"Hack Nerd Font Mono", "Hack Nerd Font", ' +
  '"FiraCode Nerd Font Mono", "FiraCode Nerd Font"';

/** One pick of the Settings font dropdown. */
export interface FontPreset {
  /** Store value: '' means the system default stack. */
  value: string;
  /** CSS family shown in the dropdown and the preview. */
  css: string;
}

/** Curated mono faces; each renders only when actually installed, exactly
 *  like a hand-written font stack. */
export const FONT_PRESETS: readonly FontPreset[] = [
  { value: '', css: SYSTEM_MONO },
  { value: 'Menlo', css: 'Menlo' },
  { value: 'Monaco', css: 'Monaco' },
  { value: 'SF Mono', css: '"SF Mono"' },
  { value: 'JetBrains Mono', css: '"JetBrains Mono"' },
  { value: 'Fira Code', css: '"Fira Code"' },
  { value: 'Hack', css: 'Hack' },
  { value: 'MesloLGS NF', css: '"MesloLGS NF"' }
];

export const FONT_SIZES: readonly number[] = [11, 12, 13, 14, 16, 18];
export const MIN_FONT_SIZE = 8;
export const MAX_FONT_SIZE = 24;
export const DEFAULT_FONT_SIZE = 13;

/** The terminal's color scheme: follow the app theme, or one of the built-in
 *  palettes (brand dark/light plus Solarized, Gruvbox, Dracula, Nord, Tokyo
 *  Night — see theme/terminalTheme.ts). */
export type TerminalScheme =
  | 'follow'
  | 'dark'
  | 'light'
  | 'solarized-dark'
  | 'solarized-light'
  | 'gruvbox-dark'
  | 'dracula'
  | 'nord'
  | 'tokyo-night';

/** Backwards-compatible alias: the persisted field keeps its old name. */
export type TerminalColorScheme = TerminalScheme;

export const SCHEME_IDS: readonly TerminalScheme[] = [
  'follow',
  'dark',
  'light',
  'solarized-dark',
  'solarized-light',
  'gruvbox-dark',
  'dracula',
  'nord',
  'tokyo-night'
];

/** A per-terminal override: unset fields fall through to the global prefs. */
export interface TerminalOverride {
  fontFamily?: string;
  fontSize?: number;
  colorScheme?: TerminalScheme;
}

/** What one terminal actually uses: the global prefs with the tab's override
 *  on top. Pure, so the view derives it from the two stores. */
export function resolvePrefs(global: TerminalPrefs, override?: TerminalOverride): TerminalPrefs {
  if (!override) return global;
  return {
    fontFamily: override.fontFamily ?? global.fontFamily,
    fontSize: override.fontSize ?? global.fontSize,
    colorScheme: override.colorScheme ?? global.colorScheme
  };
}

export interface TerminalPrefs {
  /** '' selects the system default stack (see {@link FONT_PRESETS}). */
  fontFamily: string;
  fontSize: number;
  colorScheme: TerminalColorScheme;
}

/** The full xterm `fontFamily` option for the current prefs: the chosen face
 *  first, the system stack behind it, the Nerd Font tail last. A family with
 *  spaces is quoted — CSS needs "SF Mono", not SF Mono. */
export function xtermFontFamily(prefs: TerminalPrefs): string {
  const face = prefs.fontFamily.trim();
  if (!face) return `${SYSTEM_MONO}, ${NERD_TAIL}`;
  const css = face.includes(' ') && !face.startsWith('"') ? `"${face}"` : face;
  return `${css}, ${SYSTEM_MONO}, ${NERD_TAIL}`;
}

/** Coerce an untrusted persisted value into valid prefs, per field. */
function parsePrefs(raw: unknown): TerminalPrefs {
  const v = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>;
  const size = typeof v.fontSize === 'number' ? Math.round(v.fontSize) : DEFAULT_FONT_SIZE;
  return {
    fontFamily: typeof v.fontFamily === 'string' ? v.fontFamily : '',
    fontSize: Math.min(MAX_FONT_SIZE, Math.max(MIN_FONT_SIZE, size)),
    colorScheme: SCHEME_IDS.find((s) => s === v.colorScheme) ?? 'follow'
  };
}

function mirroredPrefs(): TerminalPrefs {
  try {
    const raw = localStorage.getItem(LOCAL_KEY);
    return parsePrefs(raw ? JSON.parse(raw) : null);
  } catch {
    return parsePrefs(null); // localStorage unavailable or corrupt: defaults.
  }
}

function mirrorLocal(prefs: TerminalPrefs): void {
  try {
    localStorage.setItem(LOCAL_KEY, JSON.stringify(prefs));
  } catch {
    // localStorage unavailable (hardened webview): the store copy is canonical.
  }
}

async function persistStore(prefs: TerminalPrefs): Promise<void> {
  try {
    const { load } = await import('@tauri-apps/plugin-store');
    const store = await load(STORE_FILE);
    await store.set(STORE_KEY, prefs);
    await store.save();
  } catch {
    // Not under Tauri (tests, vite preview): the localStorage mirror suffices.
  }
}

function createTerminalPrefs() {
  const initial = mirroredPrefs();
  const { subscribe, set: setStore } = writable<TerminalPrefs>(initial);
  let current = initial;
  let interacted = false;

  // `user` marks a deliberate change: it writes the canonical store and
  // blocks a late hydrate from reverting it.
  function apply(prefs: TerminalPrefs, user: boolean): void {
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
    /** Size for the zoom chords and the segmented picker alike. */
    setFontSize: (fontSize: number) => apply({ ...current, fontSize }, true),
    setColorScheme: (colorScheme: TerminalColorScheme) => apply({ ...current, colorScheme }, true),
    /** Reconcile with the canonical tauri-plugin-store value (called from the layout's onMount). */
    async hydrate(): Promise<void> {
      try {
        const { load } = await import('@tauri-apps/plugin-store');
        const store = await load(STORE_FILE);
        const saved = await store.get<unknown>(STORE_KEY);
        if (!interacted && saved !== undefined) apply(parsePrefs(saved), false);
      } catch {
        // Store unreachable: keep the mirrored value.
      }
    }
  };
}

export const terminalPrefs = createTerminalPrefs();
