import { expect, test } from 'vitest';
import { comparisons, missingNote, pagesLabel, shotLabel } from '../comparisons-logic.ts';
import type { Entry } from '../rust/Entry.ts';
import type { Side } from '../rust/Side.ts';

const shot = (side: Side, page: string, image: string | undefined = `/${page}-${side}.jpg`): Entry => ({
    kind: 'tool',
    id: 't',
    name: 'browser_screenshot',
    summary: '',
    input: {},
    output: 'Taken',
    is_error: false,
    image,
    compared: { side, page },
});

test('a page’s before and after pictures are paired by its name, in the order taken', () => {
    const entries: Entry[] = [
        { kind: 'user', text: 'Restyle the shop.' },
        shot('before', 'Checkout'),
        shot('before', 'Cart'),
        { kind: 'tool', id: 'e', name: 'Edit', summary: '', input: {}, output: 'ok', is_error: false },
        shot('after', 'cart'),
        shot('after', 'Checkout'),
    ];
    expect(comparisons(entries)).toStrictEqual([
        { key: 'checkout', page: 'Checkout', before: '/Checkout-before.jpg', after: '/Checkout-after.jpg' },
        { key: 'cart', page: 'Cart', before: '/Cart-before.jpg', after: '/cart-after.jpg' },
    ]);
});

test('a follow-up replaces the after picture, never how the page looked at first', () => {
    const entries = [
        shot('before', 'Cart', '/loading.jpg'),
        shot('before', 'Cart', '/original.jpg'),
        shot('after', 'Cart', '/first.jpg'),
        shot('before', 'Cart', '/first-again.jpg'),
        shot('after', 'Cart', '/second.jpg'),
    ];
    expect(comparisons(entries)).toMatchObject([{ before: '/original.jpg', after: '/second.jpg' }]);
});

test('a page with one picture says which is missing', () => {
    const [cart] = comparisons([shot('before', 'Cart')]);
    const [added] = comparisons([shot('after', 'New page')]);
    const [both] = comparisons([shot('before', 'Cart'), shot('after', 'Cart')]);
    expect([cart, added, both].map((comparison) => comparison && missingNote(comparison))).toEqual(['No after picture yet', 'No before picture', null]);
});

test('screenshots the agent took only to look at aren’t compared', () => {
    const looked: Entry = { kind: 'tool', id: 't', name: 'browser_screenshot', summary: '', input: {}, output: 'Taken', is_error: false, image: '/shot.jpg' };
    expect(comparisons([looked])).toEqual([]);
    expect(pagesLabel(1)).toBe('1 page');
    expect(pagesLabel(2)).toBe('2 pages');
});

test('a kept picture says in the conversation which side of which page it is', () => {
    const entries = [shot('before', 'Cart', '/a.jpg'), shot('after', 'Cart', '/b.jpg')];
    expect(shotLabel(entries, '/a.jpg')).toEqual({ side: 'before', text: 'Before · Cart' });
    expect(shotLabel(entries, '/b.jpg')?.text).toBe('After · Cart');
    expect(shotLabel(entries, '/other.jpg')).toBeNull();
});
