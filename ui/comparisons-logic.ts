// The before and after pictures of the pages a task changed, paired from its conversation: no
// DOM, no Tauri, so it can be tested without a browser.

import type { Entry } from './rust/Entry.ts';
import type { Side } from './rust/Side.ts';

/** A page's two pictures; one is null while the agent hasn't taken it. */
type Comparison = { key: string; page: string; before: string | null; after: string | null };

/** Where the slider starts: the middle. */
const START = 50;

/**
 * The pages to compare, in the order their first picture was taken. A page's before is how it
 * looked before any change: the last one taken before its first after, so a follow-up doesn't
 * replace it. Its after is the newest.
 */
function comparisons(entries: Entry[]): Comparison[] {
    const pages = new Map<string, Comparison>();
    for (const entry of entries) {
        if (entry?.kind !== 'tool' || !entry.image || !entry.compared) continue;
        const { side, page } = entry.compared;
        const key = page.toLowerCase();
        const found = pages.get(key) ?? { key, page, before: null, after: null };
        pages.set(key, found);
        if (side === 'after') found.after = entry.image;
        else if (!found.after) found.before = entry.image;
    }
    return [...pages.values()];
}

/** What a page with one picture says about the other; null once it has both. */
function missingNote({ before, after }: Comparison): string | null {
    if (!after) return 'No after picture yet';
    if (!before) return 'No before picture';
    return null;
}

/** "3 pages", for the worktree panel. */
function pagesLabel(count: number): string {
    return `${count} ${count === 1 ? 'page' : 'pages'}`;
}

/** How a page's pictures show: next to each other, or on top of each other with a slider. */
type Mode = 'side' | 'slider';

/** The mode the user picked last; next to each other when there's none. */
function modeFrom(saved: string | null): Mode {
    return saved === 'slider' ? 'slider' : 'side';
}

function sideLabel(side: Side): string {
    return side === 'before' ? 'Before' : 'After';
}

/** What a kept picture says in the conversation, as "Before · Checkout". Null for one only to look at. */
function shotLabel(entries: Entry[], image: string): { side: Side; text: string } | null {
    for (const entry of entries) {
        if (entry?.kind === 'tool' && entry.image === image && entry.compared) {
            return { side: entry.compared.side, text: `${sideLabel(entry.compared.side)} · ${entry.compared.page}` };
        }
    }
    return null;
}

/** A picture's pixels, four bytes each, as a canvas gives them. */
type Pixels = { width: number; height: number; data: ArrayLike<number> };
type Box = { x: number; y: number; width: number; height: number };

/** The side of the squares two pictures are compared in, in pixels of the small copies. */
const CELL = 8;
/** How far a colour has to move to count, so a JPEG's noise doesn't. */
const MOVED = 24;
/** How many pixels of a square have to move. */
const ENOUGH = 2;
/** Past this share of the picture, outlines would only frame all of it. */
const MOST = 0.6;

/** Where `after` differs from `before`: boxes around what changed, or `most` when nearly all did. */
type Changes = { boxes: Box[]; most: boolean };

/** Compare two pictures of the same width. Where only the taller one goes on, it changed. */
function changes(before: Pixels, after: Pixels): Changes {
    const width = Math.min(before.width, after.width);
    const height = Math.max(before.height, after.height);
    const shared = Math.min(before.height, after.height);
    const columns = Math.ceil(width / CELL);
    const rows = Math.ceil(height / CELL);
    const moved = (x: number, y: number): boolean => {
        const [a, b] = [(y * before.width + x) * 4, (y * after.width + x) * 4];
        return [0, 1, 2].some((channel) => Math.abs((before.data[a + channel] ?? 0) - (after.data[b + channel] ?? 0)) > MOVED);
    };
    const changed = (column: number, row: number): boolean => {
        let count = 0;
        for (let y = row * CELL; y < Math.min((row + 1) * CELL, height); y++) {
            if (y >= shared) return true;
            for (let x = column * CELL; x < Math.min((column + 1) * CELL, width); x++) {
                if (moved(x, y) && ++count >= ENOUGH) return true;
            }
        }
        return false;
    };
    const cells = new Set<number>();
    for (let row = 0; row < rows; row++) {
        for (let column = 0; column < columns; column++) if (changed(column, row)) cells.add(row * columns + column);
    }
    if (cells.size > columns * rows * MOST) return { boxes: [], most: true };

    // Squares up to one apart belong together, so a line of text is one box.
    const boxes: Box[] = [];
    while (cells.size) {
        const [first = 0] = cells;
        cells.delete(first);
        const waiting = [first];
        let [left, right, top, bottom] = [columns, 0, rows, 0];
        for (let cell = waiting.pop(); cell !== undefined; cell = waiting.pop()) {
            const [column, row] = [cell % columns, Math.floor(cell / columns)];
            [left, right, top, bottom] = [Math.min(left, column), Math.max(right, column), Math.min(top, row), Math.max(bottom, row)];
            for (let y = row - 2; y <= row + 2; y++) {
                for (let x = Math.max(column - 2, 0); x <= Math.min(column + 2, columns - 1); x++) {
                    if (cells.delete(y * columns + x)) waiting.push(y * columns + x);
                }
            }
        }
        boxes.push({ x: left * CELL, y: top * CELL, width: Math.min((right + 1) * CELL, width) - left * CELL, height: Math.min((bottom + 1) * CELL, height) - top * CELL });
    }
    return { boxes: apart(boxes), most: false };
}

/** Boxes that overlap become one around both. */
function apart(boxes: Box[]): Box[] {
    const left: Box[] = [];
    for (let box of boxes) {
        for (let index = left.findIndex((other) => overlap(box, other)); index >= 0; index = left.findIndex((other) => overlap(box, other))) {
            const [other = box] = left.splice(index, 1);
            const [x, y] = [Math.min(box.x, other.x), Math.min(box.y, other.y)];
            box = { x, y, width: Math.max(box.x + box.width, other.x + other.width) - x, height: Math.max(box.y + box.height, other.y + other.height) - y };
        }
        left.push(box);
    }
    return left;
}

function overlap(a: Box, b: Box): boolean {
    return a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;
}

/** "2 changes outlined", or why nothing is. */
function changesNote({ boxes, most }: Changes): string {
    if (most) return 'Most of the page changed';
    if (!boxes.length) return 'No visible change';
    return `${boxes.length} ${boxes.length === 1 ? 'change' : 'changes'} outlined`;
}

/** The part of `box` on a picture `height` tall, in percent of it; null when the picture ends above it. */
function placed(box: Box, width: number, height: number): Box | null {
    const tall = Math.min(box.y + box.height, height) - box.y;
    if (tall <= 0) return null;
    return { x: (box.x / width) * 100, y: (box.y / height) * 100, width: (box.width / width) * 100, height: (tall / height) * 100 };
}

export { START, changes, changesNote, comparisons, missingNote, modeFrom, pagesLabel, placed, shotLabel, sideLabel };
export type { Changes, Comparison, Mode, Pixels };
