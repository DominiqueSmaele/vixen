import { expect, test } from 'vitest';
import { afterRead, afterSave, canEdit, canEditChanged, changedNote, indentUnit, isUnsaved, lineCount, newDraft, offsetOfLine, startLine, tab } from '../edit-file-logic.ts';
import { agent, fileDiff } from './fixtures.ts';

const file = (text: string | null, problem: string | null = null) => ({ path: 'a.txt', text, problem });

test('a file just opened is not unsaved, whatever its line endings', () => {
    const draft = newDraft('one', 'a.txt', 'a\r\nb\rc\n');
    expect(draft.text).toBe('a\nb\nc\n');
    expect(isUnsaved(draft)).toBe(false);
    expect(isUnsaved({ ...draft, text: 'a\nb\nc' })).toBe(true);
});

test('a save keeps what was typed since, as unsaved', () => {
    const typed = { ...newDraft('one', 'a.txt', 'a\r\n'), text: 'b\nmore' };
    const saved = afterSave(typed, { saved: true, file: file('b\r\n') });
    expect(saved).toMatchObject({ opened: 'b\r\n', text: 'b\nmore', theirs: null });
    expect(isUnsaved(saved)).toBe(true);
});

test('a refused save keeps what was typed and what the editor opened, so the next one is refused too', () => {
    const typed = { ...newDraft('one', 'a.txt', 'a'), text: 'mine' };
    const refused = afterSave(typed, { saved: false, file: file('theirs') });
    expect(refused).toMatchObject({ opened: 'a', text: 'mine' });
    expect(changedNote(refused)).toEqual({ text: 'This file changed since you opened it, so Vixen won’t save over it.', loadable: true });
});

test('a file that changes on disk is said to have, until it holds what was opened again', () => {
    const draft = newDraft('one', 'a.txt', 'a');
    expect(changedNote(draft)).toBeNull();
    const changed = afterRead(draft, file('b'));
    expect(changedNote(changed)?.loadable).toBe(true);
    expect(changedNote(afterRead(changed, file('a')))).toBeNull();
    const gone = changedNote(afterRead(draft, file(null, "“a.txt” isn't in this task's files any more.")));
    expect(gone).toEqual({ text: "“a.txt” isn't in this task's files any more. Copy your text to keep it.", loadable: false });
});

test('only a task with a worktree of its own can be edited', () => {
    const ready = agent({ base_commit: 'abc', status: 'idle' });
    expect(canEdit(ready)).toBe(true);
    expect(canEdit({ ...ready, status: 'working' }), 'also while its agent works').toBe(true);
    for (const no of [{ base_commit: '' }, { looking: true }, { role: 'reviewer' as const }, { status: 'preparing' as const }])
        expect(canEdit({ ...ready, ...no }), JSON.stringify(no)).toBe(false);
    expect(canEdit(null)).toBe(false);
});

test('a deleted or binary file among the changes can’t be opened to edit', () => {
    expect(canEditChanged(fileDiff({}))).toBe(true);
    expect(canEditChanged(fileDiff({ status: 'deleted' }))).toBe(false);
    expect(canEditChanged(fileDiff({ binary: true }))).toBe(false);
});

test('the editor opens at the first change on screen, or else the file’s first change', () => {
    const diff = fileDiff({
        hunks: [
            {
                header: '@@',
                lines: [
                    { kind: 'context', old_number: 7, new_number: 7, text: 'a' },
                    { kind: 'added', old_number: null, new_number: 8, text: 'b' },
                ],
            },
        ],
    });
    expect(
        startLine(
            [
                { number: 40, changed: false },
                { number: 42, changed: true },
            ],
            diff,
        ),
    ).toBe(42);
    expect(startLine([{ number: 40, changed: false }], diff)).toBe(40);
    expect(startLine([], diff)).toBe(8);
    expect(startLine([], null)).toBe(1);
});

test('a line is found by its number, and one past the end is the last', () => {
    expect([1, 2, 3, 9].map((line) => offsetOfLine('ab\nc\nd', line))).toEqual([0, 3, 5, 5]);
    expect(lineCount('a\n')).toBe(2);
});

test('a level of indentation is what the file uses', () => {
    expect(indentUnit('a\n  b\n    c')).toBe('  ');
    expect(indentUnit('a\n\tb\n\t\tc\n  d')).toBe('\t');
    expect(indentUnit('/*\n * a\n */')).toBe('    ');
});

/** `text` once Tab typed what it does there, with what's selected in brackets. */
function pressed(text: string, back = false): string {
    const [start, end] = [text.indexOf('['), text.indexOf(']') - 1];
    const bare = text.replace(/[[\]]/g, '');
    const typed = tab(bare, start, end, back);
    const next = bare.slice(0, typed.from) + typed.text + bare.slice(typed.to);
    return `${next.slice(0, typed.start)}[${next.slice(typed.start, typed.end)}]${next.slice(typed.end)}`;
}

test('Tab types a level where the caret is, and moves every line of a selection', () => {
    expect(pressed('a\n  b[]')).toBe('a\n  b  []');
    expect(pressed('  x\n[a\n\nb]\nc')).toBe('  x\n  [a\n\n  b]\nc');
    expect(pressed('  x\n[a\n]b')).toBe('  x\n  [a\n]b');
});

test('Shift Tab moves lines a level back, and leaves ones at the edge alone', () => {
    expect(pressed('  a\n    b[]', true)).toBe('  a\n  b[]');
    expect(pressed('[  a\nb\n    c]', true)).toBe('[a\nb\n  c]');
    expect(pressed('a[]', true)).toBe('a[]');
    expect(pressed('x\n [] b', true)).toBe('x\n[]b');
});
