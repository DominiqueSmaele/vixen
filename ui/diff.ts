// The rows of a file's changes, stacked or side by side as Settings says: for the Changes view
// (agents.ts), which adds comments to them, and the file beside a conversation (files.ts).

import { escapeHtml } from './app.ts';
import * as Diff from './diff-logic.ts';
import { look } from './look.ts';
import type { FileDiff } from './rust/FileDiff.ts';
import type { Line } from './rust/Line.ts';

/** What a view adds to a line: HTML before its number, and in a row under it. */
type LineExtras = { beside?: (line: Line) => string; under?: (line: Line) => string };

/** Tasks whose whitespace changes the user asked to see, though Settings hides them. */
const whitespaceShown = new Set<string>();

/** Show task `id`'s whitespace changes, or hide them again. */
export function toggleWhitespace(id: string): void {
    if (!whitespaceShown.delete(id)) whitespaceShown.add(id);
}

/** Whether task `id`'s whitespace changes are shown only because the user asked. */
export function whitespaceAsked(id: string): boolean {
    return look().hideWhitespace && whitespaceShown.has(id);
}

/** A file of task `id` as its changes are drawn, and how many of them are left out. */
export function shownDiff(file: FileDiff, id: string): Diff.ShownDiff {
    return look().hideWhitespace && !whitespaceShown.has(id) ? Diff.withoutWhitespace(file) : { file, hidden: 0 };
}

/** Whether changes drawn `width` pixels wide go side by side: Settings says so, and there's room. */
export function drawsSideBySide(width: number): boolean {
    return look().sideBySide && Diff.sideBySideFits(width, look().codeScale);
}

function sign(line: Line): string {
    return line.kind === 'added' ? '+' : line.kind === 'removed' ? '−' : '';
}

function stackedHtml(line: Line, { beside, under }: LineExtras): string {
    const below = under?.(line) ?? '';
    return `
        <tr class="diff-line ${line.kind}" data-line="${line.new_number ?? ''}">
            <td class="diff-number">${beside?.(line) ?? ''}${line.old_number ?? ''}</td>
            <td class="diff-number">${line.new_number ?? ''}</td>
            <td class="diff-sign">${sign(line)}</td>
            <td class="diff-text">${escapeHtml(line.text)}</td>
        </tr>${below ? `<tr class="diff-comments"><td colspan="4">${below}</td></tr>` : ''}`;
}

/** Two lines beside each other. One that didn't change is the new file's, so its extras go on the right. */
function pairHtml({ left, right }: Diff.Pair, { beside, under }: LineExtras): string {
    const old = left?.kind === 'removed' ? left : null;
    const side = (line: Line | null, number: number | null | undefined, extra: string) =>
        line
            ? `<td class="diff-number ${line.kind}">${extra}${number ?? ''}</td><td class="diff-sign ${line.kind}">${sign(line)}</td><td class="diff-text ${line.kind}">${escapeHtml(line.text)}</td>`
            : '<td class="diff-none" colspan="3"></td>';
    const below = [old, right].map((line) => (line ? (under?.(line) ?? '') : ''));
    return `
        <tr class="diff-line" data-line="${right?.new_number ?? ''}">
            ${side(left, left?.old_number, old ? (beside?.(old) ?? '') : '')}
            ${side(right, right?.new_number, right ? (beside?.(right) ?? '') : '')}
        </tr>${below.some(Boolean) ? `<tr class="diff-comments">${below.map((html) => `<td colspan="3">${html}</td>`).join('')}</tr>` : ''}`;
}

/** The table of a file's changes, as `shownDiff` gave them. */
export function diffTableHtml({ file, hidden }: Diff.ShownDiff, sideBySide: boolean, extras: LineExtras = {}): string {
    const columns = sideBySide ? 6 : 4;
    const note = (text: string) => `<table class="diff-table"><tr><td colspan="${columns}" class="diff-note">${text}</td></tr></table>`;
    if (file.binary) return note('Binary file');
    if (hidden && !file.hunks.length) return note('Only whitespace changed.');
    const rows = file.hunks.map((hunk) => {
        const lines = sideBySide ? Diff.sideBySide(hunk.lines).map((pair) => pairHtml(pair, extras)) : hunk.lines.map((line) => stackedHtml(line, extras));
        const label = Diff.hunkLabel(hunk.header);
        return `${label === null ? '' : `<tr class="diff-hunk"><td colspan="${columns}">${escapeHtml(label)}</td></tr>`}${lines.join('')}`;
    });
    // Both sides get the same room, however long their lines are.
    const half = '<col class="diff-number-column"><col class="diff-sign-column"><col>';
    return `<table class="diff-table ${sideBySide ? 'diff-sides' : ''}">${sideBySide ? `<colgroup>${half}${half}</colgroup>` : ''}${rows.join('')}</table>`;
}
