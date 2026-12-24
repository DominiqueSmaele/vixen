import { expect, test } from 'vitest';
import type { Entry } from '../rust/Entry.ts';
import { conversationMarkdown, matchCount, matchesIn, stepMatch } from '../title-logic.ts';

test('text is found whatever its capitals, and signs mean only themselves', () => {
    expect(matchesIn(['Cart and cart'], 'CART')).toEqual([
        { start: { text: 0, offset: 0 }, end: { text: 0, offset: 4 } },
        { start: { text: 0, offset: 9 }, end: { text: 0, offset: 13 } },
    ]);
    expect(matchesIn(['a.b axb /ping (x) a-b'], 'a.b').length).toBe(1);
    expect(matchesIn(['a.b axb /ping (x) a-b'], '/ping (x) a-b').length).toBe(1);
    expect(matchesIn(['anything'], '  '), 'nothing typed').toEqual([]);
});

test('a match runs through a bold word and starts and ends in the right text', () => {
    expect(matchesIn(['Add a ', 'health', ' status'], 'a health s')).toEqual([{ start: { text: 0, offset: 4 }, end: { text: 2, offset: 2 } }]);
    expect(matchesIn(['Add a ', 'health', ' status'], 'health'), 'the whole of one text').toEqual([{ start: { text: 1, offset: 0 }, end: { text: 1, offset: 6 } }]);
    expect(matchesIn(['İİ cart'], 'cart'), 'letters that grow in lower case').toEqual([{ start: { text: 0, offset: 3 }, end: { text: 0, offset: 7 } }]);
});

test('stepping through matches goes round at either end', () => {
    expect(stepMatch(2, 3, 1)).toBe(0);
    expect(stepMatch(0, 3, -1)).toBe(2);
    expect(stepMatch(-1, 0, 1)).toBe(-1);
    expect([matchCount('', -1, 0), matchCount('x', -1, 0), matchCount('x', 1, 3)]).toEqual(['', 'No matches', '2 of 3']);
});

test('a copied conversation holds the messages and replies, not the tool calls', () => {
    const entries: Entry[] = [
        { kind: 'user', text: 'Add /ping', images: [] },
        { kind: 'notice', text: 'Worktree ready', is_error: false },
        { kind: 'assistant', text: 'Done.\n' },
    ];
    expect(conversationMarkdown('Health route', entries)).toBe('# Health route\n\n## You\n\nAdd /ping\n\n## Agent\n\nDone.\n');
});
