import { expect, test } from 'vitest';
import { SHORTCUTS, actionFor, inTerminal, keysOf, listKeyFor, stepTask, togglesPlan } from '../shortcuts-logic.ts';
import type { Press } from '../shortcuts-logic.ts';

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
    expect(actionFor(press('/'))).toBe('shortcuts');
    expect(actionFor(press('L', { key: 'L' })), 'with Caps Lock on too').toBe('focus-message');
});

test('in the terminal ⌘K clears it, ⌘. and ⌘F are left to it, and the rest still work', () => {
    expect(inTerminal('palette')).toBe('clear-terminal');
    expect(inTerminal('stop')).toBe(null);
    expect(inTerminal('find-task')).toBe(null);
    expect(inTerminal('terminal'), '⌘J still hides it').toBe('terminal');
    expect(inTerminal('new-task')).toBe('new-task');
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

test('keys without ⌘, or with Control, or with other modifiers are left alone', () => {
    expect(actionFor(press('n', { metaKey: false }))).toBe(null);
    expect(actionFor(press('n', { ctrlKey: true }))).toBe(null);
    expect(actionFor(press('n', { shiftKey: true }))).toBe(null);
    expect(actionFor(press('k', { altKey: true }))).toBe(null);
    expect(actionFor(press('c')), '⌘C copies as usual').toBe(null);
    expect(actionFor(press('5'))).toBe(null);
});

test('every shortcut is listed once, with the keys that trigger it', () => {
    const actions = SHORTCUTS.map((shortcut) => shortcut.action);
    expect(new Set(actions).size).toBe(actions.length);
    expect(keysOf('settings')).toBe('⌘,');
    expect(keysOf('next-task')).toBe('⌥⌘↓');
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
    expect(keysOf('plan-mode')).toBe('⇧Tab');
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
