<script lang="ts">
  // CodeMirror 6 wrapper for the remote file viewer (tech-gui.md §2.2). The
  // editor packages are dynamically imported — first open pays the chunk, the
  // rest of the app never loads it (the xterm precedent). Read-only, wrap and
  // the language each live in a Compartment, so toggling one keeps history and
  // scroll; the document itself is only replaced wholesale (a refresh or a
  // reload after save), which also resets the dirty baseline.
  import { onMount, onDestroy } from 'svelte';
  import { editorTheme } from '$lib/theme/editorTheme';
  import type { Loader } from '$lib/editorLanguages';
  import { viewerPrefs } from '$lib/stores/viewerPrefs';

  let {
    doc,
    readOnly = false,
    language,
    onDoc,
    onSave,
    font,
    fontSize,
    contrast = 'follow'
  }: {
    /** The file's whole content; a change from above replaces the document. */
    doc: string;
    readOnly?: boolean;
    /** The lazy language loader for this file's extension, if any. */
    language?: Loader;
    /** Reports the document's current text on every change. */
    onDoc?: (text: string) => void;
    /** Mod-s / Cmd-s. */
    onSave?: () => void;
    /** Restyling hooks for the SQL editor's Settings card. A CSS font-family
     *  value and a px size ride the editor theme's `--editor-font` /
     *  `--editor-font-size` variables (live, no view rebuild); `contrast`
     *  pins the editor to one theme's tokens instead of following the app. */
    font?: string;
    fontSize?: number;
    contrast?: 'follow' | 'dark' | 'light';
  } = $props();

  let host = $state<HTMLElement>();
  // $state.raw: an EditorView must not be proxied — CodeMirror mutates itself.
  let view = $state.raw<import('@codemirror/view').EditorView>();
  // The pieces the compartments reconfigure with, captured at build.
  let cm: {
    EditorView: typeof import('@codemirror/view').EditorView;
    EditorState: typeof import('@codemirror/state').EditorState;
    lineWrapping: import('@codemirror/state').Extension;
    readOnly: import('@codemirror/state').Compartment;
    language: import('@codemirror/state').Compartment;
  } | null = null;
  let unsubscribe: (() => void) | undefined;

  onMount(() => {
    let dead = false;
    void (async () => {
      const [{ EditorView, keymap, lineNumbers, highlightActiveLine },
             { EditorState, Compartment },
             { history, historyKeymap, indentWithTab },
             { searchKeymap, highlightSelectionMatches }] =
        await Promise.all([
          import('@codemirror/view'),
          import('@codemirror/state'),
          import('@codemirror/commands'),
          import('@codemirror/search')
        ]);
      if (dead || !host) return;
      const readOnlyC = new Compartment();
      const languageC = new Compartment();
      // Soft-wrap follows the viewer's preference, not a prop — the header
      // toggle flips the store and this compartment together.
      const wrapC = new Compartment();
      const readonlyExts = () => [
        EditorState.readOnly.of(readOnly),
        EditorView.editable.of(!readOnly)
      ];
      cm = {
        EditorView,
        EditorState,
        lineWrapping: EditorView.lineWrapping,
        readOnly: readOnlyC,
        language: languageC
      };
      const built = new EditorView({
        parent: host,
        state: EditorState.create({
          doc,
          extensions: [
            editorTheme(),
            lineNumbers(),
            highlightActiveLine(),
            history(),
            highlightSelectionMatches(),
            keymap.of([
              {
                key: 'Mod-s',
                preventDefault: true,
                run: () => {
                  onSave?.();
                  return true;
                }
              },
              ...historyKeymap,
              ...searchKeymap,
              indentWithTab
            ]),
            readOnlyC.of(readonlyExts()),
            languageC.of([]),
            wrapC.of($viewerPrefs.wrap ? EditorView.lineWrapping : []),
            // The live text: the viewer compares it against the file to know
            // dirty, and saves exactly what is on screen.
            EditorView.updateListener.of((update) => {
              if (update.docChanged) onDoc?.(update.state.doc.toString());
            })
          ]
        })
      });
      view = built;
      void loadLanguage(language);
      // The wrap toggle reconfigures the one live editor directly; the store is
      // the source of truth and every future editor picks it up at build.
      unsubscribe = viewerPrefs.subscribe((prefs) => {
        built.dispatch({
          effects: wrapC.reconfigure(prefs.wrap ? EditorView.lineWrapping : [])
        });
      });
    })();
    onDestroy(() => {
      dead = true;
      unsubscribe?.();
      view?.destroy();
    });
  });

  // A language change swaps the parser in place; a stale load (the file changed
  // mid-flight) is dropped by the sequence check.
  let langSeq = 0;
  function loadLanguage(loader: Loader | undefined): void {
    const target = view;
    const facets = cm;
    if (!target || !facets) return;
    const seq = ++langSeq;
    if (!loader) {
      target.dispatch({ effects: facets.language.reconfigure([]) });
      return;
    }
    void loader().then((ext) => {
      if (seq === langSeq && view === target) {
        target.dispatch({ effects: facets.language.reconfigure(ext) });
      }
    });
  }
  $effect(() => loadLanguage(language));

  // Read-only flips the edit facets without losing position or history.
  $effect(() => {
    const ro = readOnly;
    const target = view;
    const facets = cm;
    if (!target || !facets) return;
    target.dispatch({
      effects: facets.readOnly.reconfigure([
        facets.EditorState.readOnly.of(ro),
        facets.EditorView.editable.of(!ro)
      ])
    });
  });

  // A new document from above (a reload, or the saved content echoed back)
  // replaces the buffer and reports the new baseline text.
  $effect(() => {
    const text = doc;
    const target = view;
    if (!target || target.state.doc.toString() === text) return;
    target.dispatch({
      changes: { from: 0, to: target.state.doc.length, insert: text }
    });
    onDoc?.(text);
  });
</script>

<!-- The scroll lives inside CodeMirror; the host just fills the viewer body.
     The style/data-theme attributes retheme in place: the editor theme reads
     its tokens from CSS variables, and [data-theme] on any element now swaps
     the token set (app.css), so a pinned contrast or font never rebuilds the
     view — history, cursor and scroll all survive a Settings change. -->
<div
  bind:this={host}
  class="h-full overflow-hidden"
  data-theme={contrast !== 'follow' ? contrast : undefined}
  style="{font ? `--editor-font: ${font};` : ''}{fontSize ? `--editor-font-size: ${fontSize}px;` : ''}"
></div>

<style>
  /* CodeMirror sizes itself to the host; the viewer gives it a fixed body. */
  div :global(.cm-editor) {
    height: 100%;
  }
</style>
