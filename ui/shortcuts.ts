// The keyboard shortcuts as the user set them: what the rest of the UI shows and matches, and
// the list ⌘/ opens, where each can be changed by pressing its new keys.
// Uses app.ts's escapeHtml, need and showDialog; settings.ts saves the changes, and actions.ts
// says which projects' actions have keys of their own.

import { clearActionKeys, openTaskActions } from './actions.ts';
import { holdersOf, keysOfAction } from './actions-logic.ts';
import { agentState } from './agents.ts';
import { escapeHtml, need, showDialog } from './app.ts';
import { saveShortcuts } from './settings.ts';
import * as Logic from './shortcuts-logic.ts';
import type { Action, SavedShortcuts, Shortcuts } from './shortcuts-logic.ts';

/** `editing` is the row that waits for keys or has something to say about the ones pressed. */
type Editing = { action: Action; waiting: boolean; note: string; offer: { keys: string; replaced: Action | null } | null };

const shortcutState: { saved: SavedShortcuts; current: Shortcuts; showing: boolean; editing: Editing | null } = {
    saved: {},
    current: Logic.shortcutsFrom({}),
    showing: false,
    editing: null,
};

/** The shortcuts in use now. */
function currentShortcuts(): Shortcuts {
    return shortcutState.current;
}

/** Take the shortcuts Settings has saved, and show them wherever a tooltip names one. */
function takeShortcuts(saved: SavedShortcuts): void {
    shortcutState.saved = saved;
    shortcutState.current = Logic.shortcutsFrom(saved);
    document.querySelectorAll<HTMLElement>('[data-shortcut-of]').forEach((element) => {
        element.title = Logic.withKeys(element.dataset.shortcutLabel ?? '', shortcutState.current[element.dataset.shortcutOf as Action] ?? '');
    });
}

/** The attributes of a button whose tooltip names its shortcut, kept up to date when it changes. */
function shortcutTitle(label: string, action: Action): string {
    return `title="${escapeHtml(Logic.withKeys(label, shortcutState.current[action]))}" data-shortcut-of="${action}" data-shortcut-label="${escapeHtml(label)}"`;
}

// ---- Pressing new keys ------------------------------------------------------------------

/** Who gets the next keys pressed, while a shortcut is being changed. */
let recorder: { take: (keys: string) => void; cancel: () => void } | null = null;

/** Give the next keys pressed to `take` instead of the app, until `stopRecording`. Escape cancels. */
function recordKeys(take: (keys: string) => void, cancel: () => void): void {
    recorder = { take, cancel };
}

function stopRecording(): void {
    recorder = null;
}

// Before any other listener, so the keys pressed do nothing else.
window.addEventListener(
    'keydown',
    (event) => {
        if (!recorder) return;
        event.preventDefault();
        event.stopImmediatePropagation();
        if (event.isComposing || event.repeat || Logic.onlyHeld(event)) return;
        const keys = Logic.keysFromPress(event);
        if (keys === '⎋') recorder.cancel();
        else recorder.take(keys);
    },
    true,
);

// ---- The list ---------------------------------------------------------------------------

function rowHtml({ action, keys: standard, label }: (typeof Logic.SHORTCUTS)[number]): string {
    const keys = shortcutState.current[action];
    const editing = shortcutState.editing?.action === action ? shortcutState.editing : null;
    const button = (what: string, text: string) =>
        `<button type="button" class="link-button shortcut-tool" data-shortcut-${what}="${action}" aria-label="${text} the shortcut for ${escapeHtml(label)}">${text}</button>`;
    return `
        <li class="shortcut-row">
            <span class="shortcut-label">${escapeHtml(label)}</span>
            ${keys === standard ? '' : button('reset', 'Reset')}
            ${keys && action !== 'settings' ? button('clear', 'Clear') : ''}
            <button type="button" class="shortcut-keys ${editing?.waiting ? 'waiting' : ''}" data-shortcut-change="${action}" title="Change" aria-label="${escapeHtml(`${label}: ${keys || 'no shortcut'}. Change`)}">${editing?.waiting ? 'Press keys…' : escapeHtml(keys || 'None')}</button>
            ${editing?.note ? `<span class="shortcut-note" role="status">${escapeHtml(editing.note)}${editing.offer ? ' <button type="button" class="link-button" data-shortcut-replace>Replace</button>' : ''}</span>` : ''}
        </li>`;
}

function renderShortcuts(focus?: Action): void {
    const list = document.querySelector('#shortcut-editor');
    if (!list) return;
    const changed = Logic.SHORTCUTS.some(({ action, keys }) => shortcutState.current[action] !== keys);
    // The open task's own actions are changed in their project's settings.
    const own = openTaskActions().filter((action) => keysOfAction(action));
    const ownRows = own.map(
        (action) =>
            `<li class="shortcut-row"><span class="shortcut-label">${escapeHtml(action.name)}</span><kbd class="shortcut-keys">${escapeHtml(keysOfAction(action))}</kbd></li>`,
    );
    list.innerHTML = `
        <ul class="shortcut-list">${Logic.SHORTCUTS.map(rowHtml).join('')}</ul>
        ${ownRows.length ? `<h3 class="shortcut-heading">Project actions</h3><ul class="shortcut-list">${ownRows.join('')}</ul>` : ''}
        ${changed ? '<button type="button" class="link-button shortcut-reset-all" data-shortcut-reset-all>Reset All</button>' : ''}`;
    if (!focus) return;
    const offered = list.querySelector<HTMLElement>('[data-shortcut-replace]');
    (offered ?? list.querySelector<HTMLElement>(`[data-shortcut-change="${focus}"]`))?.focus();
}

/** Stop changing a shortcut, leaving it as it was. */
function endEditing(): void {
    const action = shortcutState.editing?.action;
    stopRecording();
    shortcutState.editing = null;
    renderShortcuts(action);
}

/** Wait for the new keys of `action`. */
function change(action: Action): void {
    shortcutState.editing = { action, waiting: true, note: '', offer: null };
    recordKeys((keys) => void pick(action, keys), endEditing);
    renderShortcuts(action);
}

/** Give `action` these keys, or say why not: another action's are only taken once the user agrees. */
async function pick(action: Action, keys: string): Promise<void> {
    const problem = Logic.problemWith(keys, action);
    if (problem) {
        shortcutState.editing = { action, waiting: true, note: problem, offer: null };
        renderShortcuts(action);
        return;
    }
    stopRecording();
    const holder = Logic.holderOf(shortcutState.current, keys, action);
    const own = holdersOf(agentState.projects, keys).map((held) => `“${held.action.name}” in ${held.project.name}`);
    if (holder || own.length) {
        const holders = holder ? `“${Logic.labelOf(holder)}”` : own.join(' and ');
        shortcutState.editing = { action, waiting: false, note: `${keys} is used by ${holders}.`, offer: { keys, replaced: holder } };
        renderShortcuts(action);
        return;
    }
    await save(Logic.withShortcut(shortcutState.saved, action, keys), action);
}

async function save(saved: SavedShortcuts, focus?: Action): Promise<void> {
    stopRecording();
    shortcutState.editing = null;
    // The toast says why when it can't be saved; the list then shows the shortcuts as they were.
    await saveShortcuts(saved);
    renderShortcuts(focus);
}

/** Give `action` these keys and take them from whatever has them, a project's actions too. */
async function replace(action: Action, keys: string, replaced: Action | null): Promise<void> {
    await save(Logic.withShortcut(shortcutState.saved, action, keys, replaced), action);
    // Only once it has them: when it couldn't be saved, everything stays as it was.
    if (shortcutState.current[action] === keys) await clearActionKeys(keys);
}

/** Clear Vixen's shortcuts that have one of `keys`, which the user gave to a project's action. */
async function giveUpKeys(keys: string[]): Promise<void> {
    let saved = shortcutState.saved;
    for (const taken of keys) {
        const holder = Logic.holderOf(shortcutState.current, taken, null);
        if (holder) saved = Logic.withShortcut(saved, holder, '');
    }
    if (saved !== shortcutState.saved) await saveShortcuts(saved);
}

function onListClick(event: Event): void {
    const button = event.target instanceof Element ? event.target.closest<HTMLElement>('button') : null;
    if (!button) return;
    const { shortcutChange, shortcutReset, shortcutClear } = button.dataset;
    const { editing } = shortcutState;
    if (shortcutChange) {
        if (editing?.waiting && editing.action === shortcutChange) endEditing();
        else change(shortcutChange as Action);
    } else if (shortcutReset) void pick(shortcutReset as Action, Logic.defaultKeys(shortcutReset as Action));
    else if (shortcutClear) void save(Logic.withShortcut(shortcutState.saved, shortcutClear as Action, ''), shortcutClear as Action);
    else if (button.dataset.shortcutResetAll !== undefined)
        void save(Logic.resetShortcuts(agentState.projects.flatMap((project) => (project.settings.actions ?? []).map((own) => own.shortcut))));
    else if (button.dataset.shortcutReplace !== undefined && editing?.offer) {
        void replace(editing.action, editing.offer.keys, editing.offer.replaced).catch(() => {});
    }
}

/** Open the list of shortcuts, to read or to change. */
function showShortcuts(): void {
    if (shortcutState.showing) return;
    shortcutState.showing = true;
    shortcutState.editing = null;
    void showDialog({
        title: 'Keyboard shortcuts',
        body: '<p class="shortcut-intro">Click a shortcut, then press its new keys. In an empty message box, ↑ and ↓ bring back what you sent.</p><div id="shortcut-editor"></div>',
        actions: [{ label: 'Done', value: null }],
    }).finally(() => {
        shortcutState.showing = false;
        shortcutState.editing = null;
        stopRecording();
    });
    need('#shortcut-editor').addEventListener('click', onListClick);
    renderShortcuts();
}

export { currentShortcuts, giveUpKeys, recordKeys, shortcutTitle, showShortcuts, stopRecording, takeShortcuts };
