import { expect, test } from 'vitest';
import { changes, changesNote, comparisons, missingNote, modeFrom, pagesLabel, placed, shotLabel } from '../comparisons-logic.ts';
import type { Pixels } from '../comparisons-logic.ts';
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

/** A white picture with each of `blocks` painted in its shade of grey. */
function picture(width: number, height: number, blocks: { x: number; y: number; size: number; shade: number }[] = []): Pixels {
    const data = new Uint8ClampedArray(width * height * 4).fill(255);
    for (const { x, y, size, shade } of blocks) {
        for (let row = y; row < y + size; row++) data.fill(shade, (row * width + x) * 4, (row * width + x + size) * 4);
    }
    return { width, height, data };
}

test('what changed between two pictures gets a box around each place, and noise gets none', () => {
    const before = picture(160, 160);
    const noisy = picture(160, 160, [{ x: 0, y: 0, size: 160, shade: 245 }]);
    expect(changes(before, noisy), 'a JPEG’s noise').toEqual({ boxes: [], most: false });
    const after = picture(160, 160, [
        { x: 8, y: 8, size: 16, shade: 0 },
        { x: 104, y: 96, size: 8, shade: 0 },
    ]);
    expect(changes(before, after).boxes).toEqual([
        { x: 8, y: 8, width: 16, height: 16 },
        { x: 104, y: 96, width: 8, height: 8 },
    ]);
});

test('a page that grew has its new part outlined on the after picture only', () => {
    const { boxes } = changes(picture(160, 80), picture(160, 120));
    expect(boxes).toEqual([{ x: 0, y: 80, width: 160, height: 40 }]);
    const [grown = { x: 0, y: 0, width: 0, height: 0 }] = boxes;
    expect(placed(grown, 160, 80), 'the before ends above it').toBeNull();
    expect(placed(grown, 160, 160)).toEqual({ x: 0, y: 50, width: 100, height: 25 });
});

test('a page that changed nearly everywhere says so rather than being framed whole', () => {
    const all = changes(picture(80, 80), picture(80, 80, [{ x: 0, y: 0, size: 80, shade: 0 }]));
    expect(all).toEqual({ boxes: [], most: true });
    expect(changesNote(all)).toBe('Most of the page changed');
    expect(changesNote({ boxes: [], most: false })).toBe('No visible change');
    expect(changesNote({ boxes: [{ x: 0, y: 0, width: 8, height: 8 }], most: false })).toBe('1 change outlined');
});

test('a kept picture says in the conversation which side of which page it is', () => {
    const entries = [shot('before', 'Cart', '/a.jpg'), shot('after', 'Cart', '/b.jpg')];
    expect(shotLabel(entries, '/a.jpg')).toEqual({ side: 'before', text: 'Before · Cart' });
    expect(shotLabel(entries, '/b.jpg')?.text).toBe('After · Cart');
    expect(shotLabel(entries, '/other.jpg')).toBeNull();
});

test('pictures show side by side until the slider is picked', () => {
    expect([null, 'nonsense', 'side', 'slider'].map(modeFrom)).toEqual(['side', 'side', 'side', 'slider']);
});
