import { expect, test } from 'vitest';
import {
    actionFor as actionWith,
    digitWithCommand,
    holderOf,
    inTerminal as inTerminalWith,
    keysFromPress,
    listKeyFor as listKeyWith,
    problemWith,
    resetShortcuts,
    SHORTCUTS,
    shortcutsFrom,
    stepTask,
    togglesPlan as togglesPlanWith,
    withKeys,
    withShortcut,
} from '../shortcuts-logic.ts';
import type { Press } from '../shortcuts-logic.ts';

const defaults = shortcutsFrom({});
const actionFor = (pressed: Press) => actionWith(pressed, defaults);
const listKeyFor = (pressed: Press) => listKeyWith(pressed, defaults);
const togglesPlan = (pressed: Press) => togglesPlanWith(pressed, defaults);

const press = (key: string, more: Partial<Press> = {}): Press => ({ key, metaKey: true, shiftKey: false, altKey: false, ctrlKey: false, ...more });

test('the common Mac shortcuts each do one thing', () => {
    expect(actionFor(press('n'))).toBe('new-task');
    expect(actionFor(press('k'))).toBe('palette');
    expect(actionFor(press(','))).toBe('settings');
    expect(actionFor(press('.'))).toBe('stop');
    expect(actionFor(press('1'))).toBe('agents');
    expect(actionFor(press('2'))).toBe('mail');
    expect(actionFor(press('3'))).toBe('services');
    expect(actionFor(press('4'))).toBe('webhooks');
    expect(actionFor(press('5'))).toBe('requests');
    expect(actionFor(press('/'))).toBe('shortcuts');
    expect(actionFor(press('L', { key: 'L' })), 'with Caps Lock on too').toBe('focus-message');
});

test('in the terminal ⌘K clears it, ⌘. and ⌘F are left to it, and the rest still work', () => {
    const inTerminal = (key: string) => inTerminalWith(press(key), defaults);
    expect(inTerminal('k')).toBe('clear-terminal');
    expect(inTerminal('.')).toBe(null);
    expect(inTerminal('f')).toBe(null);
    expect(inTerminal('j'), '⌘J still hides it').toBe('terminal');
    expect(inTerminal('n')).toBe('new-task');
});

test('in the terminal a changed shortcut works with ⌘, and any other key stays the shell’s', () => {
    const changed = shortcutsFrom({ palette: '⌘P', terminal: '⌃R', mail: 'F5', stop: '⇧⌘S' });
    const control = press('r', { metaKey: false, ctrlKey: true });
    expect(actionWith(control, changed), 'outside the terminal').toBe('terminal');
    expect(inTerminalWith(control, changed), '⌃R searches the shell’s history').toBe(null);
    expect(inTerminalWith(press('F5', { metaKey: false }), changed)).toBe(null);
    expect(inTerminalWith(press('p'), changed), 'the palette opens with its new keys').toBe('palette');
    expect(inTerminalWith(press('k'), changed), '⌘K still clears').toBe('clear-terminal');
    expect(inTerminalWith(press('s', { shiftKey: true }), changed), 'stopping is never meant for the terminal').toBe(null);
    expect(inTerminalWith(press('k'), shortcutsFrom({ palette: '⌘P', mail: '⌘K' })), 'unless ⌘K was given to something else').toBe('mail');
});

test('tasks are stepped through with ⌥⌘ and the arrows, or ⌘⇧ and the brackets wherever they sit', () => {
    expect(actionFor(press('ArrowDown', { altKey: true }))).toBe('next-task');
    expect(actionFor(press('ArrowUp', { altKey: true }))).toBe('previous-task');
    expect(actionFor(press('}', { shiftKey: true, code: 'BracketRight' }))).toBe('next-task');
    expect(actionFor(press('{', { shiftKey: true, code: 'BracketLeft' }))).toBe('previous-task');
});

test('⇧⌘F finds in the conversation and ⇧⌘P pins the task, apart from ⌘F', () => {
    expect(actionFor(press('F', { shiftKey: true }))).toBe('find-in-task');
    expect(actionFor(press('P', { shiftKey: true }))).toBe('pin-task');
    expect(actionFor(press('f'))).toBe('find-task');
});

test('⇧⌘E marks a file as viewed', () => {
    expect(actionFor(press('E', { shiftKey: true }))).toBe('view-file');
});

test('keys without ⌘, or with Control, or with other modifiers are left alone', () => {
    expect(actionFor(press('n', { metaKey: false }))).toBe(null);
    expect(actionFor(press('n', { ctrlKey: true }))).toBe(null);
    expect(actionFor(press('n', { shiftKey: true }))).toBe(null);
    expect(actionFor(press('k', { altKey: true }))).toBe(null);
    expect(actionFor(press('c')), '⌘C copies as usual').toBe(null);
    expect(actionFor(press('6'))).toBe(null);
});

test('every shortcut is listed once, with the keys that trigger it', () => {
    const actions = SHORTCUTS.map((shortcut) => shortcut.action);
    expect(new Set(actions).size).toBe(actions.length);
    expect(defaults.settings).toBe('⌘,');
    expect(defaults['next-task']).toBe('⌥⌘↓');
    for (const { action, keys } of SHORTCUTS) expect(problemWith(keys, action), keys).toBe(null);
});

test('stepping goes through the tasks in order and stops at either end', () => {
    const ids = ['a', 'b', 'c'];
    expect(stepTask(ids, 'a', 1)).toBe('b');
    expect(stepTask(ids, 'c', 1)).toBe('c');
    expect(stepTask(ids, 'a', -1)).toBe('a');
    expect(stepTask(ids, null, 1), 'none selected starts at the top').toBe('a');
    expect(stepTask(ids, 'gone', -1), 'or the bottom going up').toBe('c');
    expect(stepTask([], 'a', 1)).toBe(null);
});

test('shift tab in the message box switches plan on or off, and tab alone moves on as usual', () => {
    expect(togglesPlan(press('Tab', { metaKey: false, shiftKey: true }))).toBe(true);
    expect(togglesPlan(press('Tab', { metaKey: false }))).toBe(false);
    expect(togglesPlan(press('Tab', { shiftKey: true }))).toBe(false);
    expect(actionFor(press('Tab', { metaKey: false, shiftKey: true })), 'it is no app-wide shortcut').toBe(null);
    expect(defaults['plan-mode']).toBe('⇧Tab');
    expect(togglesPlanWith(press('Tab', { metaKey: false, shiftKey: true }), shortcutsFrom({ 'plan-mode': '⌃G' }))).toBe(false);
    expect(togglesPlanWith(press('g', { metaKey: false, ctrlKey: true }), shortcutsFrom({ 'plan-mode': '⌃G' }))).toBe(true);
});

/** A key press without ⌘, unless `more` holds it. */
const bare = (key: string, more: Partial<Press> = {}): Press => press(key, { metaKey: false, ...more });

test('the mail and webhook lists move, delete and search with bare keys, and ⌘F searches too', () => {
    expect(listKeyFor(bare('j'))).toBe('next');
    expect(listKeyFor(bare('ArrowDown'))).toBe('next');
    expect(listKeyFor(bare('k'))).toBe('previous');
    expect(listKeyFor(bare('ArrowUp'))).toBe('previous');
    expect(listKeyFor(bare('Backspace'))).toBe('delete');
    expect(listKeyFor(bare('Delete'))).toBe('delete');
    expect(listKeyFor(bare('/'))).toBe('search');
    expect(listKeyFor(bare('f', { metaKey: true }))).toBe('search');
});

test('keys held with a modifier leave the mail and webhook lists alone, as they are shortcuts of their own', () => {
    expect(listKeyFor(bare('k', { metaKey: true }))).toBeNull();
    expect(listKeyFor(bare('j', { metaKey: true }))).toBeNull();
    expect(listKeyFor(bare('ArrowDown', { metaKey: true, altKey: true }))).toBeNull();
    expect(listKeyFor(bare('/', { metaKey: true }))).toBeNull();
    expect(listKeyFor(bare('Backspace', { altKey: true }))).toBeNull();
    expect(listKeyFor(bare('j', { ctrlKey: true }))).toBeNull();
    expect(listKeyFor(bare('f', { metaKey: true, shiftKey: true }))).toBeNull();
});

test('the mail and webhook lists search with the keys that search tasks', () => {
    const changed = shortcutsFrom({ 'find-task': '⇧⌘F' });
    expect(listKeyWith(press('f', { shiftKey: true }), changed)).toBe('search');
    expect(listKeyWith(press('f'), changed)).toBeNull();
});

// What macOS reports for each key with ⌘ held, read from its Belgian, French and US layouts.
test('on a Belgian or French keyboard the default shortcuts work, with the keys as they are marked', () => {
    expect(actionFor(press('&', { code: 'Digit1' })), '⌘ and the 1 key').toBe('agents');
    expect(actionFor(press('é', { code: 'Digit2' }))).toBe('mail');
    expect(actionFor(press("'", { code: 'Digit4' }))).toBe('webhooks');
    expect(actionFor(press('/', { code: 'Period', shiftKey: true })), '/ is typed with Shift').toBe('shortcuts');
    expect(actionFor(press('.', { code: 'Comma', shiftKey: true })), '. is typed with Shift').toBe('stop');
    expect(actionFor(press(',', { code: 'KeyM' }))).toBe('settings');
    expect(digitWithCommand(press('&', { code: 'Digit1' })), 'and picks from the model menu').toBe(1);
    expect(digitWithCommand(press('1', { code: 'Digit1', shiftKey: true }))).toBe(1);
    expect(digitWithCommand(press('à', { code: 'Digit0' }))).toBe(null);
});

test('a key press is written by the letter on the key, whatever its place, and Shift only when it counts', () => {
    expect(keysFromPress(press('a', { code: 'KeyQ' })), 'AZERTY').toBe('⌘A');
    expect(keysFromPress(press('A', { code: 'KeyQ', shiftKey: true })), 'AZERTY').toBe('⇧⌘A');
    expect(keysFromPress(press('a', { code: 'KeyA', shiftKey: true })), 'US').toBe('⇧⌘A');
    expect(keysFromPress(press('[', { code: 'BracketLeft', shiftKey: true })), 'US').toBe('⇧⌘[');
    expect(keysFromPress(press('[', { code: 'BracketLeft' })), 'US').toBe('⌘[');
    expect(keysFromPress(press('1', { code: 'Digit1', shiftKey: true })), 'either').toBe('⇧⌘1');
    expect(keysFromPress(press('k', { ctrlKey: true, shiftKey: true }))).toBe('⌃⇧⌘K');
    expect(keysFromPress(press('ArrowUp', { altKey: true }))).toBe('⌥⌘↑');
    expect(keysFromPress(press('F5', { metaKey: false }))).toBe('F5');
    expect(keysFromPress(press('Dead')), 'a key that waits for a letter').toBe('');
    expect(keysFromPress(press('Shift', { shiftKey: true }))).toBe('');
});

test('keys that can’t work, or that macOS or typing needs, are refused with the reason', () => {
    for (const keys of ['⌘Q', '⌘W', '⌘C', '⌘V', '⌘X', '⌘A', '⌘Z', '⇧⌘Z', '⌘H', '⌘M', '⌃⌘F', '⇧⌘4', 'F11', '⌃F2', '⌃←']) {
        expect(problemWith(keys, 'mail'), keys).toBe(`macOS uses ${keys} itself.`);
    }
    for (const keys of ['J', '⇧J', '⌥J', '/', '↑']) expect(problemWith(keys, 'mail'), keys).toContain('Hold ⌘ or ⌃');
    for (const keys of ['⌘↩', '⎋', '⌘⌫', '⇧Tab', '⌃Space']) expect(problemWith(keys, 'mail'), keys).toContain('needed for typing');
    for (const keys of ['⌘←', '⇧⌘↑', '⌃A', '⌃E']) expect(problemWith(keys, 'mail'), keys).toContain('Text boxes use');
    expect(problemWith('⌥⌘Å', 'mail'), 'what ⌥⌘A gives').toContain('With ⌥');
    expect(problemWith('⌘,', 'mail')).toBe('⌘, always opens Settings.');
    for (const keys of ['', '⌘', 'Mail', '⌘⇧P', '⌘p', '⌘Å Å']) expect(problemWith(keys, 'mail'), keys).toBe('That key can’t be a shortcut.');
    for (const keys of ['⇧⌘M', '⌃M', '⌃⌘E', '⌥⌘1', '⌥⌘→', 'F5', '⇧F5', '⌘[', '⌘É']) expect(problemWith(keys, 'mail'), keys).toBe(null);
});

test('only what differs from the defaults is saved', () => {
    const moved = withShortcut({}, 'mail', '⇧⌘M');
    expect(moved).toEqual({ mail: '⇧⌘M' });
    expect(withShortcut(moved, 'mail', '⌘2'), 'back to the default').toEqual({});
    expect(withShortcut(moved, 'stop', ''), 'cleared').toEqual({ mail: '⇧⌘M', stop: '' });
    expect(withShortcut({ later: '⌘E' }, 'mail', '⇧⌘M'), 'what a newer Vixen saved stays').toEqual({ later: '⌘E', mail: '⇧⌘M' });
});

test('keys another action has are found, and taking them leaves that action without', () => {
    expect(holderOf(defaults, '⌘J', 'mail')).toBe('terminal');
    expect(holderOf(defaults, '⌘J', 'terminal'), 'its own').toBe(null);
    expect(holderOf(shortcutsFrom({ stop: '' }), '', 'mail')).toBe(null);
    const saved = withShortcut({}, 'mail', '⌘J', 'terminal');
    expect(saved).toEqual({ terminal: '', mail: '⌘J' });
    const now = shortcutsFrom(saved);
    expect([now.mail, now.terminal]).toEqual(['⌘J', '']);
    expect(actionWith(press('j'), now)).toBe('mail');
    expect(actionWith(press('2'), now), 'its old keys do nothing').toBe(null);
});

test('there is always a way back into Settings', () => {
    const moved = shortcutsFrom({ settings: '⇧⌘S' });
    expect(actionWith(press('s', { shiftKey: true }), moved)).toBe('settings');
    expect(actionWith(press(','), moved), '⌘, still works too').toBe('settings');
    expect(shortcutsFrom({ settings: '' }).settings, 'cleared by hand').toBe('⌘,');
    expect(shortcutsFrom({ settings: '⌘Q' }).settings).toBe('⌘,');
    expect(actionWith(press(','), shortcutsFrom({ mail: '⌘,' })), 'taken by hand').toBe('settings');
    expect(withShortcut({ settings: '⇧⌘S' }, 'mail', '⇧⌘S', 'settings'), 'giving up its keys, it goes back to its own').toEqual({ mail: '⇧⌘S' });
});

test('saved shortcuts that can’t work are passed over, and a default gives way to the user’s pick', () => {
    const now = shortcutsFrom({ mail: '⌘C', services: 'nonsense', agents: '⇧⌘G', webhooks: '⇧⌘G', nothing: '⌘E' });
    expect([now.mail, now.services]).toEqual(['⌘2', '⌘3']);
    expect([now.agents, now.webhooks], 'the same keys twice: the first has them').toEqual(['⇧⌘G', '⌘4']);
    const picked = shortcutsFrom({ mail: '⌘J' });
    expect([picked.mail, picked.terminal], 'as when a later Vixen adds a default the user has in use').toEqual(['⌘J', '']);
});

test('⌘⇧[ and ⌘⇧] stop moving between tasks once those have other keys', () => {
    const bracket = press('[', { shiftKey: true, code: 'BracketLeft' });
    expect(actionWith(bracket, defaults)).toBe('previous-task');
    expect(actionWith(bracket, shortcutsFrom({ 'previous-task': '' }))).toBe(null);
    expect(actionWith(bracket, shortcutsFrom({ mail: '⇧⌘[' }))).toBe('mail');
});

test('a tooltip names the shortcut only when there is one', () => {
    expect(withKeys('Terminal', '⌘J')).toBe('Terminal (⌘J)');
    expect(withKeys('Terminal', '')).toBe('Terminal');
});

test('resetting all leaves a default cleared while a project’s action has its keys', () => {
    expect(resetShortcuts([])).toEqual({});
    expect(resetShortcuts(['⌘J', '⇧⌘M', ''])).toEqual({ terminal: '' });
});
