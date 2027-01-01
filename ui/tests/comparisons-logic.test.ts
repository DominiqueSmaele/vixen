import { expect, test } from 'vitest';
import { comparisons, missingNote, pagesLabel, shotLabel, sizeLabel, widthOf } from '../comparisons-logic.ts';
import type { Entry } from '../rust/Entry.ts';
import type { Side } from '../rust/Side.ts';

const shot = (side: Side, page: string, image: string | undefined = `/${page}-${side}.jpg`, size?: string): Entry => ({
    kind: 'tool',
    id: 't',
    name: 'browser_screenshot',
    summary: '',
    input: {},
    output: 'Taken',
    is_error: false,
    image,
    compared: { side, page, size },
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
        { key: 'checkout', page: 'Checkout', size: 'desktop 1280×800', before: '/Checkout-before.jpg', after: '/Checkout-after.jpg', elsewhere: null },
        { key: 'cart', page: 'Cart', size: 'desktop 1280×800', before: '/Cart-before.jpg', after: '/cart-after.jpg', elsewhere: null },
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

const PHONE = 'phone 390×844';

test('a page shown at two sizes is two to compare, and one from before sizes were kept is the desktop’s', () => {
    const list = comparisons([
        shot('before', 'Cart', '/old.jpg'),
        shot('before', 'Cart', '/phone.jpg', PHONE),
        shot('after', 'cart', '/phone-2.jpg', PHONE),
        shot('after', 'Cart', '/new.jpg', 'desktop 1280×800'),
    ]);
    expect(list).toMatchObject([
        { before: '/old.jpg', after: '/new.jpg' },
        { before: '/phone.jpg', after: '/phone-2.jpg' },
    ]);
    expect(new Set(list.map(({ key }) => key)).size).toBe(2);
    expect(list.map(sizeLabel)).toEqual([null, 'Phone 390×844']);
    expect(list.map(widthOf)).toEqual([1280, 390]);
});

test('a before and after at different sizes are never a pair, and each says where the other is', () => {
    const list = comparisons([shot('before', 'Cart', '/a.jpg'), shot('after', 'Cart', '/b.jpg', PHONE)]);
    expect(list.map(missingNote)).toEqual(['After picture is at another size: phone 390×844', 'Before picture is at another size: desktop 1280×800']);
    // Halfway through taking both sizes again, the other is only still to come.
    const halfway = comparisons([shot('before', 'Cart', '/a.jpg'), shot('before', 'Cart', '/b.jpg', PHONE), shot('after', 'Cart', '/c.jpg', PHONE)]);
    expect(halfway.map(missingNote)).toEqual(['No after picture yet', null]);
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
    expect(shotLabel([shot('before', 'Cart', '/c.jpg', PHONE)], '/c.jpg')?.text).toBe('Before · Cart · phone 390×844');
});
