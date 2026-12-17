// The list of keyboard shortcuts ⌘/ and ⌘K open.

import { escapeHtml, showDialog } from './app.ts';
import { SHORTCUTS } from './shortcuts-logic.ts';

let showing = false;

export function showShortcuts(): void {
    if (showing) return;
    showing = true;
    const rows = SHORTCUTS.map(
        (shortcut) => `<li class="shortcut-row"><span>${escapeHtml(shortcut.label)}</span><kbd class="shortcut-keys">${escapeHtml(shortcut.keys)}</kbd></li>`,
    ).join('');
    void showDialog({ title: 'Keyboard shortcuts', body: `<ul class="shortcut-list">${rows}</ul>`, actions: [{ label: 'Done', value: null }] }).finally(() => {
        showing = false;
    });
}
