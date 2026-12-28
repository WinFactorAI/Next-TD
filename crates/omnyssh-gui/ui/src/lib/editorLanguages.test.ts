import { describe, expect, it } from 'vitest';
import { languageFor } from './editorLanguages';

// Only the key lookup is pure; the loaders themselves are dynamic imports the
// e2e suite exercises for real. Here: every ops-relevant extension maps, and
// nothing exotic throws.

describe('languageFor', () => {
  it('maps the first-class language extensions', () => {
    for (const name of [
      'hosts.json',
      'app.js',
      'index.mjs',
      'main.ts',
      'Widget.tsx',
      'serve.py',
      'main.rs',
      'query.sql',
      'config.xml',
      'logo.svg',
      'Info.plist',
      'index.html',
      'page.htm',
      'App.vue',
      'style.css',
      'README.md',
      'README.markdown'
    ]) {
      expect(languageFor(name), name).toBeTypeOf('function');
    }
  });

  it('maps the legacy stream modes an SSH box actually holds', () => {
    for (const name of [
      'deploy.sh',
      'run.bash',
      'login.zsh',
      'ci.yml',
      'stack.yaml',
      'Cargo.toml',
      'sshd.conf',
      'app.properties',
      'nginx.nginx'
    ]) {
      expect(languageFor(name), name).toBeTypeOf('function');
    }
  });

  it('matches by final extension, case-insensitively', () => {
    expect(languageFor('APP.JSON')).toBe(languageFor('data.json'));
    expect(languageFor('photo.jpg')).toBeUndefined();
  });

  it('returns undefined for plain text, unknown, and extensionless names', () => {
    expect(languageFor('NOTES.txt')).toBeUndefined();
    expect(languageFor('Makefile')).toBeUndefined();
    expect(languageFor('.bashrc')).toBeUndefined();
  });
});
