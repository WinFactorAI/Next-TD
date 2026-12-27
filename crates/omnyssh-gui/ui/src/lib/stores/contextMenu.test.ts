// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { get } from 'svelte/store';
import { contextMenu } from './contextMenu';

describe('contextMenu store', () => {
  it('opens with position and items, replacing any prior menu', () => {
    contextMenu.open(10, 20, [{ kind: 'item', label: 'a', run: () => {} }]);
    contextMenu.open(30, 40, [{ kind: 'separator' }]);
    expect(get(contextMenu)).toEqual({ x: 30, y: 40, items: [{ kind: 'separator' }] });
  });

  it('closes back to null', () => {
    contextMenu.open(0, 0, []);
    contextMenu.close();
    expect(get(contextMenu)).toBeNull();
  });
});
