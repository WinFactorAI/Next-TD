// Context-menu item builders for the app's own right-click menu
// (stores/contextMenu.ts). Labels resolve at open time; the pure builders stay
// unit-testable. Cut/copy/select-all ride `document.execCommand` inside the
// click gesture — deprecated but the only path that works in every webview —
// and paste reads the clipboard backend-side (see ipc readClipboard), splicing
// the text in with an `input` event so `bind:value` follows.

import { translate } from '$lib/i18n';
import { readClipboard } from '$lib/ipc/commands';
import { lastError } from '$lib/stores/notifications';
import type { ContextMenuItem } from '$lib/stores/contextMenu';

type Field = HTMLInputElement | HTMLTextAreaElement;

/** The text-like inputs a cut/copy/paste menu makes sense on. */
const TEXT_INPUTS = new Set([
  'text',
  'password',
  'search',
  'number',
  'url',
  'email',
  'tel'
]);

export function isEditableField(el: Element): el is Field {
  if (el instanceof HTMLTextAreaElement) return true;
  return el instanceof HTMLInputElement && TEXT_INPUTS.has(el.type);
}

async function runEdit(field: Field, command: 'cut' | 'copy'): Promise<void> {
  // execCommand acts on the focused element's own selection; a right-click
  // focuses the field in every webview we ship on, but focus it regardless.
  field.focus();
  document.execCommand(command);
}

/** Splice clipboard text at the caret, replacing the selection, as a real paste would. */
export async function pasteIntoField(field: Field): Promise<void> {
  try {
    const text = await readClipboard();
    if (!text) return;
    field.focus();
    const start = field.selectionStart ?? field.value.length;
    const end = field.selectionEnd ?? field.value.length;
    field.setRangeText(text, start, end, 'end');
    field.dispatchEvent(new Event('input', { bubbles: true }));
  } catch (e) {
    lastError.set(translate('terminal.pasteFailed', { reason: e instanceof Error ? e.message : String(e) }));
  }
}

/** The menu for an editable field: the native one's items, localized. */
export function editableMenuItems(field: Field): ContextMenuItem[] {
  const hasSelection = field.selectionStart !== field.selectionEnd;
  return [
    {
      kind: 'item',
      label: translate('context.cut'),
      disabled: !hasSelection,
      run: () => void runEdit(field, 'cut')
    },
    {
      kind: 'item',
      label: translate('context.copy'),
      disabled: !hasSelection,
      run: () => void runEdit(field, 'copy')
    },
    { kind: 'item', label: translate('context.paste'), run: () => void pasteIntoField(field) },
    { kind: 'separator' },
    {
      kind: 'item',
      label: translate('context.selectAll'),
      run: () => {
        field.focus();
        field.select();
      }
    }
  ];
}

/** The menu for a page selection (the select-text surfaces: output, errors, paths). */
export function copySelectionItem(selection: string): ContextMenuItem[] {
  return [
    {
      kind: 'item',
      label: translate('context.copy'),
      run: () => {
        void navigator.clipboard.writeText(selection).catch((err) =>
          lastError.set(
            translate('terminal.copyFailed', { reason: err instanceof Error ? err.message : String(err) })
          )
        );
      }
    }
  ];
}
