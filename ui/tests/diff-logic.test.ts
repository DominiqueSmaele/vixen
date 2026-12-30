import { expect, test } from 'vitest';
import { hiddenLabel, hunkLabel, sideBySide, sideBySideFits, withoutWhitespace } from '../diff-logic.ts';
import type { FileDiff } from '../rust/FileDiff.ts';
import type { Line } from '../rust/Line.ts';
import { fileDiff } from './fixtures.ts';

/** A hunk's lines as git prints them, numbered from 1: "-old", "+new" and " same". */
function lines(...printed: string[]): Line[] {
    let [old, now] = [1, 1];
    return printed.map((line): Line => {
        const text = line.slice(1);
        if (line.startsWith('-')) return { kind: 'removed', text, old_number: old++, new_number: null };
        if (line.startsWith('+')) return { kind: 'added', text, old_number: null, new_number: now++ };
        return { kind: 'context', text, old_number: old++, new_number: now++ };
    });
}

function file(...hunks: Line[][]): FileDiff {
    return fileDiff({ hunks: hunks.map((hunk, index) => ({ header: `@@ ${index} @@`, lines: hunk })), additions: 9, deletions: 9 });
}

/** Lines printed as `lines` takes them. */
function printed(shown: Line[]): string[] {
    return shown.map((line) => `${line.kind === 'added' ? '+' : line.kind === 'removed' ? '-' : ' '}${line.text}`);
}

test('side by side pairs what was removed with what replaced it, and leaves the rest of a side empty', () => {
    const pairs = sideBySide(lines(' a', '-b', '+B', '+C', ' d', '-e'));
    expect(pairs.map(({ left, right }) => [left?.text ?? null, right?.text ?? null])).toEqual([
        ['a', 'a'],
        ['b', 'B'],
        [null, 'C'],
        ['d', 'd'],
        ['e', null],
    ]);
    expect([pairs[3]?.left?.old_number, pairs[3]?.right?.new_number], 'each side has its own number').toEqual([3, 4]);
});

test('side by side drops no line of a change, whatever its shape', () => {
    const hunk = lines('+a', '-b', '-c', ' d', '-e', '+f', '+g', '+h');
    const drawn = new Set(sideBySide(hunk).flatMap(({ left, right }) => [left, right]));
    expect(hunk.every((line) => drawn.has(line))).toBe(true);
});

test('a line that only changed its whitespace is drawn unchanged, with its new text and both numbers', () => {
    const { file: shown, hidden } = withoutWhitespace(file(lines(' if (a) {', '-b();', '-gone();', '+    b();', '+c();', ' }')));
    expect(hidden).toBe(1);
    expect(printed(shown.hunks[0]?.lines ?? [])).toEqual([' if (a) {', '     b();', '-gone();', '+c();', ' }']);
    expect(shown.hunks[0]?.lines[1]).toEqual({ kind: 'context', text: '    b();', old_number: 2, new_number: 2 });
    expect([shown.additions, shown.deletions], 'the totals still count every change').toEqual([9, 9]);
});

test('a block that was wrapped and indented shows only what wraps it', () => {
    const { file: shown, hidden } = withoutWhitespace(file(lines('-a();', '-b();', '+try {', '+  a();', '+  b();', '+} catch {}')));
    expect(hidden).toBe(2);
    expect(printed(shown.hunks[0]?.lines ?? [])).toEqual(['+try {', '   a();', '   b();', '+} catch {}']);
});

test('hunks with only whitespace changes go, and the diff given isn’t changed', () => {
    const given = file(lines('-\ta', '+  a'), lines('-x', '+y'));
    const before = JSON.stringify(given);
    const { file: shown, hidden } = withoutWhitespace(given);
    expect([shown.hunks.map((hunk) => hunk.header), hidden]).toEqual([['@@ 1 @@'], 1]);
    expect(JSON.stringify(given)).toBe(before);
    expect(withoutWhitespace(file(lines('-a', '+a'))).hidden, 'only its line ending changed').toBe(1);
});

test('nothing but whitespace is ever hidden: every other line is still drawn, in order', () => {
    // Every run of up to three removed and three added lines out of these.
    const texts = ['a', ' a', 'b', ''];
    const some = (count: number): string[][] => (count ? some(count - 1).flatMap((rest) => texts.map((text) => [...rest, text])) : [[]]);
    const upToThree = [0, 1, 2, 3].flatMap(some);
    const bare = (list: string[]) => list.map((text) => text.trim());
    for (const removed of upToThree) {
        for (const added of upToThree) {
            const { file: shown } = withoutWhitespace(file(lines(...removed.map((text) => `-${text}`), ...added.map((text) => `+${text}`), ' end', '+more')));
            const drawn = shown.hunks[0]?.lines ?? [];
            const old = drawn.filter((line) => line.old_number !== null).map((line) => [line.old_number, line.text.trim()]);
            const now = drawn.filter((line) => line.new_number !== null).map((line) => [line.new_number, line.text.trim()]);
            expect(old).toEqual([...bare(removed), 'end'].map((text, index) => [index + 1, text]));
            expect(now).toEqual([...bare(added), 'end', 'more'].map((text, index) => [index + 1, text]));
        }
    }
});

test('a run too long to compare is shown whole', () => {
    const long = lines(...Array.from({ length: 1100 }, (_, index) => `-${index}`), ...Array.from({ length: 1100 }, (_, index) => `+ ${index}`));
    const { file: shown, hidden } = withoutWhitespace(file(long));
    expect([shown.hunks[0]?.lines.length, hidden]).toEqual([2200, 0]);
});

test('says how many changes are hidden', () => {
    expect([hiddenLabel(0), hiddenLabel(1), hiddenLabel(12)]).toEqual(['', '1 whitespace change hidden', '12 whitespace changes hidden']);
});

test('two sides need room, and more of it for larger code', () => {
    expect([sideBySideFits(700, 1), sideBySideFits(600, 1), sideBySideFits(0, 1)]).toEqual([true, false, false]);
    expect(sideBySideFits(700, 1.5)).toBe(false);
});

test('a hunk says which lines it shows and what they are in, and nothing where the file starts', () => {
    expect(hunkLabel('@@ -149,2 +150,3 @@ function total(lines) {')).toBe('Lines 150–152 · function total(lines) {');
    expect(hunkLabel('@@ -9 +9 @@')).toBe('Line 9');
    expect(hunkLabel('@@ -1,2 +1,3 @@')).toBeNull();
    expect(hunkLabel('@@ -0,0 +1,401 @@'), 'a new file').toBeNull();
    expect(hunkLabel('@@ -20,3 +19,0 @@'), 'only removed lines').toBe('Lines 20–22');
    expect(hunkLabel('@@ odd')).toBe('@@ odd');
});
