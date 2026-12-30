import type { Extension } from '@codemirror/state';
import type { StreamParser } from '@codemirror/language';

// The viewer's language pick, by file extension. Each entry is a lazy loader:
// the CodeMirror language packages only download when a file of that type is
// first opened (the xterm dynamic-import precedent, CONTRIBUTING's minimalism).
export type Loader = () => Promise<Extension>;

const stream =
  (mode: () => Promise<StreamParser<unknown>>): Loader =>
  async () => {
    const { StreamLanguage } = await import('@codemirror/language');
    return StreamLanguage.define(await mode());
  };

const js =
  (typescript: boolean, jsx: boolean): Loader =>
  async () => {
    const { javascript } = await import('@codemirror/lang-javascript');
    return javascript({ typescript, jsx });
  };

const LOADERS: Record<string, Loader> = {
  json: async () => (await import('@codemirror/lang-json')).json(),
  js: js(false, false),
  mjs: js(false, false),
  cjs: js(false, false),
  ts: js(true, false),
  mts: js(true, false),
  jsx: js(false, true),
  tsx: js(true, true),
  py: async () => (await import('@codemirror/lang-python')).python(),
  pyw: async () => (await import('@codemirror/lang-python')).python(),
  rs: async () => (await import('@codemirror/lang-rust')).rust(),
  sql: async () => (await import('@codemirror/lang-sql')).sql(),
  xml: async () => (await import('@codemirror/lang-xml')).xml(),
  svg: async () => (await import('@codemirror/lang-xml')).xml(),
  plist: async () => (await import('@codemirror/lang-xml')).xml(),
  html: async () => (await import('@codemirror/lang-html')).html(),
  htm: async () => (await import('@codemirror/lang-html')).html(),
  vue: async () => (await import('@codemirror/lang-html')).html(),
  css: async () => (await import('@codemirror/lang-css')).css(),
  md: async () => (await import('@codemirror/lang-markdown')).markdown(),
  markdown: async () => (await import('@codemirror/lang-markdown')).markdown(),
  // Ops files through the legacy stream modes — exactly what an SSH box holds.
  // Each module's parser is a named export, picked at import time.
  sh: stream(async () => (await import('@codemirror/legacy-modes/mode/shell')).shell),
  bash: stream(async () => (await import('@codemirror/legacy-modes/mode/shell')).shell),
  zsh: stream(async () => (await import('@codemirror/legacy-modes/mode/shell')).shell),
  yml: stream(async () => (await import('@codemirror/legacy-modes/mode/yaml')).yaml),
  yaml: stream(async () => (await import('@codemirror/legacy-modes/mode/yaml')).yaml),
  toml: stream(async () => (await import('@codemirror/legacy-modes/mode/toml')).toml),
  conf: stream(async () => (await import('@codemirror/legacy-modes/mode/properties')).properties),
  env: stream(async () => (await import('@codemirror/legacy-modes/mode/properties')).properties),
  properties: stream(async () => (await import('@codemirror/legacy-modes/mode/properties')).properties),
  nginx: stream(async () => (await import('@codemirror/legacy-modes/mode/nginx')).nginx)
};

/** The loader for `name` — a filename (`query.sql`) or a bare extension
 *  (`sql`) — or undefined for plain text. */
export function languageFor(name: string): Loader | undefined {
  const ext = name.includes('.') ? name.split('.').pop()! : name;
  return LOADERS[ext.toLowerCase()];
}
