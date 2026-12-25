import { expect, test } from 'vitest';
import { type Press, type Recall, recalledText, sentMessages, stepRecall } from '../recall-logic.ts';
import type { Entry } from '../rust/Entry.ts';

const typed = (text: string): Entry => ({ kind: 'user', text, typed_by_user: true });
const older = (text: string): Entry => ({ kind: 'user', text });
const press = (key: string, held: Partial<Press> = {}): Press => ({ key, shiftKey: false, metaKey: false, ctrlKey: false, altKey: false, isComposing: false, ...held });
const up = press('ArrowUp');
const down = press('ArrowDown');

/** Press `keys` one after another in an empty box, and give what it holds after each. */
function shown(messages: string[], keys: Press[]): (string | undefined)[] {
    let recall: Recall | null = null;
    let text = '';
    return keys.map((key) => {
        const next = stepRecall(key, text, 'cart', recall, () => messages);
        if (next === undefined) return undefined;
        recall = next;
        text = recalledText(recall, 'cart') ?? '';
        return text;
    });
}

test('only what the user typed counts, and repeats in a row count once', () => {
    const vixens: Entry = { kind: 'user', text: 'Your lead wants more tests.', typed_by_user: false };
    const entries: Entry[] = [
        typed('Fix the cart'),
        { kind: 'assistant', text: 'Done' },
        typed('Go on'),
        vixens,
        typed('Go on'),
        typed('[Check] is what my message starts with'),
        typed('Fix the cart'),
    ];
    expect(sentMessages(entries, 'solo')).toEqual(['Fix the cart', 'Go on', '[Check] is what my message starts with', 'Fix the cart']);
    expect(sentMessages(entries, 'worker'), 'what the user typed to a worker counts too').toHaveLength(4);
});

test('in conversations from before Vixen kept who wrote a message, its own are known by their text', () => {
    const entries = [
        'Fix the cart',
        '[Vixen] A worker finished.',
        '[Check] The project’s check failed.',
        '[GitHub] News on your pull request',
        'A reviewer looked at your changes. Fix what they found.',
        'Vixen was closed while you were working, so your last turn stopped part-way. Carry on where you left off.',
        'Your last turn stopped with an error. Try again.',
        'Your Claude limit stopped your last turn part-way. It has reset: carry on where you left off.',
        'Vixen moved you to the Claude account “Work”, as a limit stopped your last turn part-way. Carry on where you left off.',
        'Look at the attached image.',
    ].map(older);
    expect(sentMessages(entries, 'solo')).toEqual(['Fix the cart']);
    expect(sentMessages(entries, 'worker'), 'it may be the lead’s').toEqual([]);
    expect(sentMessages(entries, 'reviewer')).toEqual([]);
});

test('↑ goes back and stays at the oldest, and ↓ goes forward to the empty box', () => {
    expect(shown(['one', 'two\nlines', 'three'], [up, up, up, up, down, down, down])).toEqual(['three', 'two\nlines', 'one', 'one', 'two\nlines', 'three', '']);
    expect(shown(['one'], [up, down, down]), '↓ in the empty box is left alone').toEqual(['one', '', undefined]);
    expect(shown([], [up]), 'nothing sent yet').toEqual([undefined]);
});

test('a message with Windows line ends is still recognized once it is in the box', () => {
    expect(sentMessages([typed('one\r\ntwo')], 'solo')).toEqual(['one\ntwo']);
});

test('the arrows move the caret in text the user typed or edited', () => {
    const recall: Recall = { taskId: 'cart', messages: ['one', 'two'], at: 1 };
    const messages = () => ['one', 'two'];
    expect(stepRecall(up, 'my draft', 'cart', null, messages)).toBeUndefined();
    expect(stepRecall(up, 'two!', 'cart', recall, messages)).toBeUndefined();
    expect(stepRecall(down, 'two!', 'cart', recall, messages)).toBeUndefined();
    expect(stepRecall(up, 'two', 'cart', null, messages), 'typed, not recalled').toBeUndefined();
});

test('modifier keys, other keys and text being composed are left alone', () => {
    for (const held of ['shiftKey', 'metaKey', 'ctrlKey', 'altKey', 'isComposing'] as const) {
        expect(
            stepRecall(press('ArrowUp', { [held]: true }), '', 'cart', null, () => ['one']),
            held,
        ).toBeUndefined();
    }
    expect(stepRecall(press('Enter'), '', 'cart', null, () => ['one'])).toBeUndefined();
});

test('a recall in one task is nothing to another', () => {
    const recall: Recall = { taskId: 'cart', messages: ['one', 'two'], at: 0 };
    expect(recalledText(recall, 'footer')).toBeNull();
    expect(stepRecall(up, 'one', 'footer', recall, () => ['other'])).toBeUndefined();
    expect(stepRecall(up, '', 'footer', recall, () => ['other'])).toEqual({ taskId: 'footer', messages: ['other'], at: 0 });
});

test('a message sent while stepping doesn’t shift the ones being stepped through', () => {
    const first = stepRecall(up, '', 'cart', null, () => ['one', 'two']) ?? null;
    const next = stepRecall(up, 'two', 'cart', first, () => ['one', 'two', 'three']) ?? null;
    expect(recalledText(next, 'cart')).toBe('one');
});
