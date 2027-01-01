// The before and after pictures of the pages a task changed, paired from its conversation: no
// DOM, no Tauri, so it can be tested without a browser.

import type { Entry } from './rust/Entry.ts';
import type { Side } from './rust/Side.ts';

/**
 * A page's two pictures at one size, such as "phone 390×844"; one is null while the agent hasn't
 * taken it. `elsewhere` is the size the missing one was taken at, when it was at another.
 */
type Comparison = { key: string; page: string; size: string; before: string | null; after: string | null; elsewhere: string | null };

/** The size of pictures from before Vixen kept it: a tab's own, `Size::default` in Rust. */
const USUAL_SIZE = 'desktop 1280×800';

/** Where the slider starts: the middle. */
const START = 50;

/**
 * The pages to compare, in the order their first picture was taken. A page's before is how it
 * looked before any change: the last one taken before its first after, so a follow-up doesn't
 * replace it. Its after is the newest. Only pictures of one size are a pair: a page shown on a
 * phone and on a desktop is two to compare.
 */
function comparisons(entries: Entry[]): Comparison[] {
    const pages = new Map<string, Comparison>();
    for (const entry of entries) {
        if (entry?.kind !== 'tool' || !entry.image || !entry.compared) continue;
        const { side, page } = entry.compared;
        const size = entry.compared.size ?? USUAL_SIZE;
        const key = size === USUAL_SIZE ? page.toLowerCase() : `${page.toLowerCase()}, ${size}`;
        const found = pages.get(key) ?? { key, page, size, before: null, after: null, elsewhere: null };
        pages.set(key, found);
        if (side === 'after') found.after = entry.image;
        else if (!found.after) found.before = entry.image;
    }
    const all = [...pages.values()];
    for (const one of all) {
        // Two halves of one page that don't fit together, rather than one still to come.
        const other = all.find(
            ({ page, before, after }) => page.toLowerCase() === one.page.toLowerCase() && (one.before ? !one.after && after && !before : one.after && before && !after),
        );
        if (other) one.elsewhere = other.size;
    }
    return all;
}

/** What a page with one picture says about the other; null once it has both. */
function missingNote({ before, after, elsewhere }: Comparison): string | null {
    if (elsewhere) return `${before ? 'After' : 'Before'} picture is at another size: ${elsewhere}`;
    if (!after) return 'No after picture yet';
    if (!before) return 'No before picture';
    return null;
}

/** "3 pages", for the worktree panel. */
function pagesLabel(count: number): string {
    return `${count} ${count === 1 ? 'page' : 'pages'}`;
}

/** The size of a page's pictures, for its heading; null for the usual one. */
function sizeLabel({ size }: Comparison): string | null {
    return size === USUAL_SIZE ? null : size.charAt(0).toUpperCase() + size.slice(1);
}

/** How wide the page was in points, to show its pictures no larger; null when the size doesn't say. */
function widthOf({ size }: Comparison): number | null {
    return Number(/ (\d+)×\d+$/.exec(size)?.[1]) || null;
}

function sideLabel(side: Side): string {
    return side === 'before' ? 'Before' : 'After';
}

/** What a kept picture says in the conversation, as "Before · Checkout". Null for one only to look at. */
function shotLabel(entries: Entry[], image: string): { side: Side; text: string } | null {
    for (const entry of entries) {
        if (entry?.kind === 'tool' && entry.image === image && entry.compared) {
            const { side, page, size } = entry.compared;
            const shownAt = size && size !== USUAL_SIZE ? ` · ${size}` : '';
            return { side, text: `${sideLabel(side)} · ${page}${shownAt}` };
        }
    }
    return null;
}

export { START, comparisons, missingNote, pagesLabel, shotLabel, sideLabel, sizeLabel, widthOf };
export type { Comparison };
