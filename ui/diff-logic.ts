// How a file's changes are laid out: side by side, and with whitespace changes left out. Only
// what is drawn changes; the diff itself, and what merging checks, stay whole. No DOM, no
// Tauri, so it can be tested without a browser.

import type { FileDiff } from './rust/FileDiff.ts';
import type { Hunk } from './rust/Hunk.ts';
import type { Line } from './rust/Line.ts';

/** A row of the side by side layout: the old file's line and the new one's. A line that didn't change is both. */
type Pair = { left: Line | null; right: Line | null };

/** A file's changes as they're drawn, and how many lines whose whitespace changed were left out. */
type ShownDiff = { file: FileDiff; hidden: number };

/** The most line pairs compared in one run of changes. A longer run is shown whole: that's never wrong, only longer. */
const MAX_COMPARED = 1_000_000;

/** The least room for code on each side, in characters, before the layout falls back to stacked. */
const MIN_COLUMNS = 40;
/** How wide a character of code is at the default size, and a side's line number and sign, in pixels. */
const COLUMN_WIDTH = 7;
const GUTTER_WIDTH = 56;

/** Split a hunk's lines into runs of changes and the lines between them. */
function runs(lines: Line[]): ({ same: Line } | { removed: Line[]; added: Line[] })[] {
    const found: ({ same: Line } | { removed: Line[]; added: Line[] })[] = [];
    let run: { removed: Line[]; added: Line[] } | null = null;
    for (const line of lines) {
        if (line.kind === 'context') {
            run = null;
            found.push({ same: line });
            continue;
        }
        if (!run) {
            run = { removed: [], added: [] };
            found.push(run);
        }
        run[line.kind].push(line);
    }
    return found;
}

/** A hunk's lines in pairs: in a run of changes, the first removed line beside the first added one, and so on. */
function sideBySide(lines: Line[]): Pair[] {
    return runs(lines).flatMap((run): Pair[] => {
        if ('same' in run) return [{ left: run.same, right: run.same }];
        return Array.from({ length: Math.max(run.removed.length, run.added.length) }, (_, index) => ({ left: run.removed[index] ?? null, right: run.added[index] ?? null }));
    });
}

/** A line's text without any whitespace, as `git diff -w` compares it. */
function bare(line: Line): string {
    return line.text.replace(/\s+/g, '');
}

/**
 * A run of changes with every line that only changed its whitespace as an unchanged one, showing
 * the new text. The lines are matched in order, as many as can be.
 */
function matchRun(removed: Line[], added: Line[]): { lines: Line[]; hidden: number } {
    const [rows, columns] = [removed.length, added.length];
    if (!rows || !columns || rows * columns > MAX_COMPARED) return { lines: [...removed, ...added], hidden: 0 };
    const [old, now] = [removed.map(bare), added.map(bare)];
    // How many lines match from `row` and `column` on: the longest common subsequence.
    const width = columns + 1;
    const matches = new Uint32Array((rows + 1) * width);
    const at = (row: number, column: number) => matches[row * width + column] ?? 0;
    for (let row = rows - 1; row >= 0; row--) {
        for (let column = columns - 1; column >= 0; column--) {
            matches[row * width + column] = old[row] === now[column] ? at(row + 1, column + 1) + 1 : Math.max(at(row + 1, column), at(row, column + 1));
        }
    }
    const lines: Line[] = [];
    let [row, column, hidden] = [0, 0, 0];
    // The added lines before the next match, kept until the removed ones are out.
    let waiting: Line[] = [];
    while (row < rows || column < columns) {
        const [before, after] = [removed[row], added[column]];
        if (before && after && old[row] === now[column]) {
            lines.push(...waiting, { kind: 'context', text: after.text, old_number: before.old_number, new_number: after.new_number });
            waiting = [];
            [row, column, hidden] = [row + 1, column + 1, hidden + 1];
        } else if (before && (!after || at(row + 1, column) >= at(row, column + 1))) {
            lines.push(before);
            row++;
        } else if (after) {
            waiting.push(after);
            column++;
        }
    }
    return { lines: [...lines, ...waiting], hidden };
}

/** A file's changes without those that are only whitespace, and without the hunks that leaves empty. */
function withoutWhitespace(file: FileDiff): ShownDiff {
    let hidden = 0;
    const hunks = file.hunks.flatMap((hunk): Hunk[] => {
        const lines = runs(hunk.lines).flatMap((run) => {
            if ('same' in run) return [run.same];
            const matched = matchRun(run.removed, run.added);
            hidden += matched.hidden;
            return matched.lines;
        });
        return lines.some((line) => line.kind !== 'context') ? [{ header: hunk.header, lines }] : [];
    });
    return hidden ? { file: { ...file, hunks }, hidden } : { file, hidden: 0 };
}

/** "2 whitespace changes hidden", or nothing when none are. */
function hiddenLabel(hidden: number): string {
    return hidden ? `${hidden} whitespace ${hidden === 1 ? 'change' : 'changes'} hidden` : '';
}

/** Whether two sides fit in `width` pixels, with code `codeScale` times its default size. */
function sideBySideFits(width: number, codeScale: number): boolean {
    return width >= 2 * (GUTTER_WIDTH + MIN_COLUMNS * COLUMN_WIDTH * codeScale);
}

/**
 * What the row over a hunk says: the lines it shows, and what they're in when git knows. Null when
 * the file simply starts there, and the header itself when it isn't one of git's.
 */
function hunkLabel(header: string): string | null {
    const parts = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@ ?(.*)$/.exec(header);
    if (!parts) return header;
    const [, old, oldCount = '1', now, nowCount = '1', within] = parts;
    // Only removed lines are left of a deleted file: they have the old numbers.
    const [first, count] = nowCount === '0' ? [Number(old), Number(oldCount)] : [Number(now), Number(nowCount)];
    if (first <= 1) return null;
    const range = count > 1 ? `Lines ${first}–${first + count - 1}` : `Line ${first}`;
    return within ? `${range} · ${within.trim()}` : range;
}

export { hiddenLabel, hunkLabel, sideBySide, sideBySideFits, withoutWhitespace };
export type { Pair, ShownDiff };
