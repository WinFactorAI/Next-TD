// CodeMirror chrome, painted from the app's CSS-variable tokens rather than
// hardcoded hex (terminalTheme.ts's sibling for the editor). The theme and
// highlight styles embed `var(--…)` values directly, so a `data-theme` swap
// recolours the editor with no rebuild; only CodeMirror's `dark` flag — a
// plain boolean the view needs up front — is read at build time. The syntax
// palette keeps the brand's monochrome-plus-status language: ink for keywords,
// green strings, amber numbers, faint comments, red errors — the same
// colour-meaning mapping the log viewer uses (highlight.ts).
import { EditorView } from '@codemirror/view';
import { syntaxHighlighting, indentUnit, HighlightStyle } from '@codemirror/language';
import { tags as t } from '@lezer/highlight';
import type { Extension } from '@codemirror/state';

/** Whether the document root currently shows the dark tokens. */
export function editorIsDark(): boolean {
  return document.documentElement.getAttribute('data-theme') === 'dark';
}

const viewTheme = EditorView.theme({
  '&': {
    height: '100%',
    // Both ride CSS variables so a host container can restyle (the SQL
    // editor's Settings card) without rebuilding the EditorView: the
    // defaults keep the file viewer exactly as it was.
    fontSize: 'var(--editor-font-size, 12px)',
    color: 'var(--text)',
    backgroundColor: 'var(--surface)'
  },
  '.cm-scroller': {
    fontFamily:
      'var(--editor-font, var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace))',
    lineHeight: '1.55'
  },
  '.cm-content': { caretColor: 'var(--accent)' },
  '.cm-cursor, .cm-dropCursor': { borderLeftColor: 'var(--accent)', borderLeftWidth: '2px' },
  '&.cm-focused': { outline: 'none' },
  '.cm-activeLine': { backgroundColor: 'color-mix(in srgb, var(--text) 4%, transparent)' },
  '.cm-gutters': { backgroundColor: 'var(--surface)', color: 'var(--text-faint)', border: 'none' },
  '.cm-activeLineGutter': { backgroundColor: 'transparent', color: 'var(--text-muted)' },
  '.cm-selectionMatch': { backgroundColor: 'color-mix(in srgb, var(--text) 10%, transparent)' },
  // Explicit so a container pinned to the other contrast class (its own
  // data-theme) still shows a readable selection.
  '.cm-selectionBackground, ::selection': {
    backgroundColor: 'color-mix(in srgb, var(--accent) 30%, transparent)'
  },
  '.cm-panels': { backgroundColor: 'var(--surface-raised)', color: 'var(--text)' },
  '.cm-searchMatch': { backgroundColor: 'color-mix(in srgb, var(--status-warn) 30%, transparent)' },
  '.cm-searchMatch-selected': {
    backgroundColor: 'color-mix(in srgb, var(--status-warn) 55%, transparent)'
  },
  '.cm-tooltip': {
    backgroundColor: 'var(--surface-raised)',
    border: '1px solid var(--border)',
    borderRadius: '8px'
  }
});

const highlight = HighlightStyle.define([
  { tag: [t.comment, t.meta], color: 'var(--text-faint)', fontStyle: 'italic' },
  { tag: [t.keyword, t.moduleKeyword], color: 'var(--text)', fontWeight: '600' },
  { tag: [t.heading, t.strong], color: 'var(--text)', fontWeight: '600' },
  { tag: t.emphasis, fontStyle: 'italic' },
  { tag: [t.link, t.url], color: 'var(--status-ok)', textDecoration: 'underline' },
  { tag: [t.string, t.special(t.string)], color: 'var(--status-ok)' },
  { tag: t.regexp, color: 'var(--status-ok)', fontStyle: 'italic' },
  { tag: [t.number, t.bool, t.null], color: 'var(--status-warn)' },
  { tag: [t.variableName, t.propertyName], color: 'var(--text)' },
  { tag: t.definition(t.variableName), color: 'var(--text)', fontWeight: '500' },
  { tag: [t.typeName, t.className, t.namespace], color: 'var(--text-muted)' },
  { tag: t.function(t.variableName), color: 'var(--text)' },
  { tag: t.attributeName, color: 'var(--text-muted)' },
  { tag: [t.atom, t.constant(t.name)], color: 'var(--status-warn)' },
  { tag: [t.operator, t.punctuation], color: 'var(--text-muted)' },
  { tag: t.invalid, color: 'var(--status-crit)' },
  { tag: t.strikethrough, textDecoration: 'line-through' }
]);

/** The editor's base extensions: tokens-painted chrome + syntax colours. The
 *  empty dark-flagged theme is how CodeMirror learns the contrast class (the
 *  old `dark` constructor option is gone). */
export function editorTheme(): Extension[] {
  return [
    viewTheme,
    EditorView.theme({}, { dark: editorIsDark() }),
    syntaxHighlighting(highlight),
    indentUnit.of('    ')
  ];
}
