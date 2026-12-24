// What a task's title menu needs worked out: finding text in the conversation, and the
// conversation as text to copy. No DOM here.

import type { Entry } from './rust/Entry.ts';

/** A place in a run of texts: which one, and how far into it. */
export type Spot = { text: number; offset: number };

/**
 * Where `query` is in texts that read on from one another, such as the parts of a paragraph with
 * a bold word in it. Capitals don't matter, and matches don't overlap.
 */
export function matchesIn(texts: string[], query: string): { start: Spot; end: Spot }[] {
    if (!query.trim()) return [];
    const spotAt = (position: number, isEnd: boolean): Spot => {
        let before = 0;
        for (const [text, value] of texts.entries()) {
            const inside = position - before;
            // On the line between two texts, a match starts in the later one and ends in the earlier one.
            if (isEnd ? inside <= value.length : inside < value.length) return { text, offset: inside };
            before += value.length;
        }
        return { text: texts.length - 1, offset: texts.at(-1)?.length ?? 0 };
    };
    // Matched on the text as it is: lower-casing it first can change its length, and so the places.
    const pattern = new RegExp(query.replace(/[\\^$.*+?()[\]{}|/]/g, String.raw`\$&`), 'giu');
    return [...texts.join('').matchAll(pattern)].map((match) => ({ start: spotAt(match.index, false), end: spotAt(match.index + match[0].length, true) }));
}

/** The match a step away, going round at either end; -1 when there are none. */
export function stepMatch(current: number, count: number, step: 1 | -1): number {
    return count ? (current + step + count) % count : -1;
}

/** What the find bar says about its matches. */
export function matchCount(query: string, current: number, count: number): string {
    if (!query.trim()) return '';
    return count ? `${current + 1} of ${count}` : 'No matches';
}

/** What was said in a conversation, as Markdown: messages and replies, without the tool calls. */
export function conversationMarkdown(title: string, entries: Entry[]): string {
    const said = entries.flatMap((entry) => {
        if ((entry.kind !== 'user' && entry.kind !== 'assistant') || !entry.text.trim()) return [];
        return [`## ${entry.kind === 'user' ? 'You' : 'Agent'}\n\n${entry.text.trim()}`];
    });
    return `${[`# ${title}`, ...said].join('\n\n')}\n`;
}
