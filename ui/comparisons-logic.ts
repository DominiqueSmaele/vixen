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

export { START, comparisons, missingNote, pagesLabel, shotLabel, sideLabel };
export type { Comparison };
