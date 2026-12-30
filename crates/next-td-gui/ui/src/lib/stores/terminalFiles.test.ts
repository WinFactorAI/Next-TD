import { describe, expect, it } from 'vitest';
import { get } from 'svelte/store';
import { createTerminalFiles } from './terminalFiles';
import { sftp } from './sftp';

// The registry's logic with the IPC swapped for fakes: memoized opens,
// late-arrival closes for destroyed tabs, and unregister hand-back.

function fakeDeps() {
  let nextId = 0;
  const opened: string[] = [];
  const listed: Array<{ sessionId: number; path: string }> = [];
  const closed: number[] = [];
  return {
    opened,
    listed,
    closed,
    deps: {
      open: async (hostName: string) => {
        opened.push(hostName);
        return ++nextId;
      },
      list: async (sessionId: number, path: string) => {
        listed.push({ sessionId, path });
      },
      close: async (sessionId: number) => {
        closed.push(sessionId);
      }
    }
  };
}

describe('createTerminalFiles', () => {
  it('opens once per tab, memoizing concurrent asks, and seeds the browse pane', async () => {
    const { deps, opened, listed } = fakeDeps();
    const files = createTerminalFiles(deps);
    const a = files.ensure(1, 'web-1');
    const b = files.ensure(1, 'web-1');
    expect(a).toBe(b);
    await a;
    await files.ensure(1, 'web-1');
    expect(opened).toEqual(['web-1']);
    expect(listed).toEqual([{ sessionId: 1, path: '.' }]);
    expect(files.get(1)).toBe(1);
    expect(get(sftp).get(1)?.hostName).toBe('web-1');
  });

  it('keeps each tab on its own session', async () => {
    const { deps } = fakeDeps();
    const files = createTerminalFiles(deps);
    await files.ensure(1, 'web-1');
    await files.ensure(2, 'db-1');
    expect(files.get(1)).toBe(1);
    expect(files.get(2)).toBe(2);
  });

  it('a failed open is not cached: the next ask retries', async () => {
    let fail = true;
    const { deps } = fakeDeps();
    const files = createTerminalFiles({
      ...deps,
      open: async (hostName: string) => {
        if (fail) throw new Error('no route to host');
        return deps.open(hostName);
      }
    });
    expect(await files.ensure(1, 'web-1')).toBeUndefined();
    fail = false;
    expect(await files.ensure(1, 'web-1')).toBe(1);
  });

  it('unregister hands the id back and clears the tab', async () => {
    const { deps } = fakeDeps();
    const files = createTerminalFiles(deps);
    await files.ensure(1, 'web-1');
    expect(files.unregister(1)).toBe(1);
    expect(files.get(1)).toBeUndefined();
    // A second unregister of the same tab has nothing to say.
    expect(files.unregister(1)).toBeUndefined();
  });

  it('an id that lands after its tab was destroyed is closed, not registered', async () => {
    let release: (() => void) | undefined;
    const gate = new Promise<void>((r) => (release = r));
    const { deps, closed } = fakeDeps();
    const files = createTerminalFiles({
      ...deps,
      open: async (hostName: string) => {
        await gate;
        return deps.open(hostName);
      }
    });
    const pending = files.ensure(1, 'web-1');
    // The tab dies while the connect is still in flight.
    files.unregister(1);
    release!();
    expect(await pending).toBeUndefined();
    expect(files.get(1)).toBeUndefined();
    expect(closed).toEqual([1]);
  });
});
