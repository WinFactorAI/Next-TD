// xterm renders outside the DOM/CSS-variable system, so its colours can't be CSS
// tokens — they're derived here from the brandbook's ink/paper language (§5.1) and
// pushed to every live terminal on theme toggle. Background/foreground/cursor mirror
// the `--surface`/`--text`/`--accent` tokens; the 16 ANSI colours are the terminal's
// content palette (what remote programs emit), reusing the app's server-state colours
// for red/green/yellow and cool blue/violet accents to stay on the monochrome brand
// tone. Both maps are tuned for AA-legible reading on their surface.
import type { ITheme } from '@xterm/xterm';
import type { Theme } from '$lib/stores/theme';
import type { TerminalScheme } from '$lib/stores/terminalPrefs';

const dark: ITheme = {
  background: '#212121', // --surface (dark)
  foreground: '#e4e7ec', // paper, softened for sustained reading
  cursor: '#ffffff', // --accent (dark)
  cursorAccent: '#212121',
  selectionBackground: 'rgba(255, 255, 255, 0.18)',
  black: '#3a3f45',
  red: '#f07777', // --status-crit (dark)
  green: '#5fd08a', // --status-ok (dark)
  yellow: '#e8c15a', // --status-warn (dark)
  blue: '#7aa2f7',
  magenta: '#bb9af7',
  cyan: '#7dcfff',
  white: '#c8ccd4',
  brightBlack: '#5b6066', // graphite
  brightRed: '#ff8f8f',
  brightGreen: '#7fe0a3',
  brightYellow: '#f0d178',
  brightBlue: '#9ab8ff',
  brightMagenta: '#d0b8ff',
  brightCyan: '#9ee0ff',
  brightWhite: '#ffffff'
};

const light: ITheme = {
  background: '#ffffff', // --surface (light)
  foreground: '#212121', // ink
  cursor: '#212121', // --accent (light)
  cursorAccent: '#ffffff',
  selectionBackground: 'rgba(33, 33, 33, 0.15)',
  black: '#212121',
  red: '#c0392b', // --status-crit (light)
  green: '#1e824c', // --status-ok (light)
  yellow: '#b7791f', // --status-warn (light)
  blue: '#2f6feb',
  magenta: '#8250df',
  cyan: '#1b7c83',
  white: '#aeb7c2', // mist
  brightBlack: '#5b6066', // graphite
  brightRed: '#d64545',
  brightGreen: '#2a9d5c',
  brightYellow: '#c88a2a',
  brightBlue: '#4785ff',
  brightMagenta: '#9a5cf0',
  brightCyan: '#2596a0',
  brightWhite: '#212121'
};

const THEMES: Record<Theme, ITheme> = { dark, light };

/** The xterm theme object for the app theme; applied to every open terminal on toggle. */
export function xtermTheme(theme: Theme): ITheme {
  return THEMES[theme];
}

// ---------------------------------------------------------------------------
// Built-in terminal color schemes
//
// The brand dark/light pair above stays the default; these are the classics
// people expect a terminal to offer. Values follow each scheme's published
// palette; selection uses a translucent wash of the scheme's own accent so it
// reads on that background.
// ---------------------------------------------------------------------------

const solarizedDark: ITheme = {
  background: '#002b36',
  foreground: '#839496',
  cursor: '#93a1a1',
  cursorAccent: '#002b36',
  selectionBackground: 'rgba(69, 113, 126, 0.45)',
  black: '#073642', red: '#dc322f', green: '#859900', yellow: '#b58900',
  blue: '#268bd2', magenta: '#d33682', cyan: '#2aa198', white: '#eee8d5',
  brightBlack: '#002b36', brightRed: '#cb4b16', brightGreen: '#586e75', brightYellow: '#657b83',
  brightBlue: '#839496', brightMagenta: '#6c71c4', brightCyan: '#93a1a1', brightWhite: '#fdf6e3'
};

const solarizedLight: ITheme = {
  background: '#fdf6e3',
  foreground: '#657b83',
  cursor: '#586e75',
  cursorAccent: '#fdf6e3',
  selectionBackground: 'rgba(238, 232, 213, 0.9)',
  black: '#073642', red: '#dc322f', green: '#859900', yellow: '#b58900',
  blue: '#268bd2', magenta: '#d33682', cyan: '#2aa198', white: '#eee8d5',
  brightBlack: '#002b36', brightRed: '#cb4b16', brightGreen: '#586e75', brightYellow: '#657b83',
  brightBlue: '#839496', brightMagenta: '#6c71c4', brightCyan: '#93a1a1', brightWhite: '#fdf6e3'
};

const gruvboxDark: ITheme = {
  background: '#282828',
  foreground: '#ebdbb2',
  cursor: '#ebdbb2',
  cursorAccent: '#282828',
  selectionBackground: 'rgba(131, 165, 152, 0.35)',
  black: '#282828', red: '#cc241d', green: '#98971a', yellow: '#d79921',
  blue: '#458588', magenta: '#b16286', cyan: '#689d6a', white: '#a89984',
  brightBlack: '#928374', brightRed: '#fb4934', brightGreen: '#b8bb26', brightYellow: '#fabd2f',
  brightBlue: '#83a598', brightMagenta: '#d3869b', brightCyan: '#8ec07c', brightWhite: '#ebdbb2'
};

const dracula: ITheme = {
  background: '#282a36',
  foreground: '#f8f8f2',
  cursor: '#f8f8f2',
  cursorAccent: '#282a36',
  selectionBackground: 'rgba(68, 71, 90, 0.9)',
  black: '#000000', red: '#ff5555', green: '#50fa7b', yellow: '#f1fa8c',
  blue: '#bd93f9', magenta: '#ff79c6', cyan: '#8be9fd', white: '#bfbfbf',
  brightBlack: '#4d4d4d', brightRed: '#ff6e67', brightGreen: '#5af78e', brightYellow: '#f4f99d',
  brightBlue: '#caa9fa', brightMagenta: '#ff92d0', brightCyan: '#9aedfe', brightWhite: '#e6e6e6'
};

const nord: ITheme = {
  background: '#2e3440',
  foreground: '#d8dee9',
  cursor: '#d8dee9',
  cursorAccent: '#2e3440',
  selectionBackground: 'rgba(67, 76, 94, 0.9)',
  black: '#3b4252', red: '#bf616a', green: '#a3be8c', yellow: '#ebcb8b',
  blue: '#81a1c1', magenta: '#b48ead', cyan: '#88c0d0', white: '#e5e9f0',
  brightBlack: '#4c566a', brightRed: '#bf616a', brightGreen: '#a3be8c', brightYellow: '#ebcb8b',
  brightBlue: '#81a1c1', brightMagenta: '#b48ead', brightCyan: '#8fbcbb', brightWhite: '#eceff4'
};

const tokyoNight: ITheme = {
  background: '#1a1b26',
  foreground: '#a9b1d6',
  cursor: '#c0caf5',
  cursorAccent: '#1a1b26',
  selectionBackground: 'rgba(51, 70, 124, 0.75)',
  black: '#32344a', red: '#f7768e', green: '#9ece6a', yellow: '#e0af68',
  blue: '#7aa2f7', magenta: '#ad8ee6', cyan: '#7dcfff', white: '#a9b1d6',
  brightBlack: '#444b6a', brightRed: '#ff7a93', brightGreen: '#b9f27c', brightYellow: '#ff9e64',
  brightBlue: '#7da6ff', brightMagenta: '#bb9af7', brightCyan: '#0db9d7', brightWhite: '#acb0d0'
};

/** The fixed palettes; 'follow' resolves through the app theme at call time. */
export const TERMINAL_SCHEMES: Record<Exclude<TerminalScheme, 'follow'>, ITheme> = {
  dark,
  light,
  'solarized-dark': solarizedDark,
  'solarized-light': solarizedLight,
  'gruvbox-dark': gruvboxDark,
  dracula,
  nord,
  'tokyo-night': tokyoNight
};

/** The xterm palette for a scheme; `follow` tracks the app theme. */
export function xtermThemeFor(scheme: TerminalScheme, appTheme: Theme): ITheme {
  return scheme === 'follow' ? xtermTheme(appTheme) : TERMINAL_SCHEMES[scheme];
}
