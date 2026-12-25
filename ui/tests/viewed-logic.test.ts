import { expect, test } from 'vitest';
import { fileToMark, isOpen, markOf, unsentLabel, viewedLabel } from '../viewed-logic.ts';
import { fileDiff } from './fixtures.ts';

test('a file is viewed only while its changes are the ones that were seen', () => {
    const marks = new Map([['cart.js', 'seen']]);
    expect(markOf(marks, { path: 'cart.js', fingerprint: 'seen' })).toBe('viewed');
    expect(markOf(marks, { path: 'cart.js', fingerprint: 'newer' })).toBe('changed');
    expect(markOf(marks, { path: 'constructor', fingerprint: 'seen' })).toBe('none');
});

test('the count leaves out files that changed since, and marks of files no longer there', () => {
    const files = [fileDiff({ path: 'a', fingerprint: '1' }), fileDiff({ path: 'b', fingerprint: '2' }), fileDiff({ path: 'c', fingerprint: '3' })];
    const marks = new Map([
        ['a', '1'],
        ['b', 'older'],
        ['gone', '4'],
    ]);
    expect(viewedLabel(marks, files)).toBe('1 of 3 viewed');
});

test('marking a file folds it, and losing the mark opens it, however it was folded', () => {
    for (const open of [true, false]) {
        expect(isOpen('viewed', 10, { open, viewed: false })).toBe(false);
        expect(isOpen('none', 10_000, { open, viewed: true }), 'unticked').toBe(true);
        expect(isOpen('changed', 10_000, { open, viewed: true }), 'changed since').toBe(true);
    }
});

test('a file stays as the user folded it while its mark stays', () => {
    for (const open of [true, false]) {
        expect(isOpen('viewed', 10, { open, viewed: true })).toBe(open);
        expect(isOpen('none', 10, { open, viewed: false })).toBe(open);
        expect(isOpen('changed', 10, { open, viewed: false })).toBe(open);
    }
});

test('drawn first, a viewed file is folded, one that changed since is open, and another is open unless it’s long', () => {
    expect(isOpen('viewed', 10, undefined)).toBe(false);
    expect(isOpen('changed', 401, undefined)).toBe(true);
    expect(isOpen('none', 400, undefined)).toBe(true);
    expect(isOpen('none', 401, undefined)).toBe(false);
});

test('a file counts its unsent comments, with the one being written once it says something', () => {
    const line = { kind: 'added', old_number: null, new_number: 1, text: 'total()' } as const;
    const file = fileDiff({ path: 'cart.js', hunks: [{ header: '@@', lines: [line] }] });
    const comment = (path: string, text: string) => ({ path, line: 1, side: 'new' as const, code: 'total()', text });
    expect(unsentLabel(file, [], null)).toBe('');
    expect(unsentLabel(file, [comment('cart.js', 'Why?'), comment('other.js', 'No.')], comment('cart.js', ' '))).toBe('1 unsent comment');
    expect(unsentLabel(file, [comment('cart.js', 'Why?')], comment('cart.js', 'And'))).toBe('2 unsent comments');
});

test('the shortcut marks the file with the keyboard, or the first in sight that isn’t viewed', () => {
    const file = (top: number, bottom: number, fields = {}) => ({ top, bottom, viewed: false, focused: false, ...fields });
    const view = { top: 100, bottom: 500 };
    expect(fileToMark([file(0, 90), file(110, 140, { viewed: true }), file(150, 300), file(310, 400)], view)).toBe(2);
    expect(fileToMark([file(110, 140, { viewed: true, focused: true }), file(150, 300)], view), 'to take its mark away').toBe(0);
    expect(fileToMark([file(0, 90, { focused: true }), file(150, 300)], view), 'scrolled away from').toBe(1);
    expect(fileToMark([file(110, 140, { viewed: true }), file(510, 900)], view), 'below the window').toBe(-1);
});
