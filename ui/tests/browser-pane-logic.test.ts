import { expect, test } from 'vitest';
import * as logic from '../browser-pane-logic.ts';
import type { Key, PageComment } from '../browser-pane-logic.ts';
import type { PageInput } from '../rust/PageInput.ts';
import type { PickedElement } from '../rust/PickedElement.ts';

const key = (name: string, more: Partial<Key> = {}): Key => ({
    key: name,
    code: '',
    keyCode: 0,
    metaKey: false,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    isComposing: false,
    ...more,
});
const mouse = (x: number, action: 'move' | 'down' | 'up' = 'move', buttons = 0): PageInput => ({
    kind: 'mouse',
    action,
    x,
    y: 0,
    button: 'none',
    buttons,
    clicks: 0,
    modifiers: 0,
});
const wheel = (dy: number): PageInput => ({ kind: 'wheel', x: 0, y: 0, dx: 0, dy, modifiers: 0 });

const element = (fields: Partial<PickedElement> = {}): PickedElement => ({
    label: 'button.pay',
    selector: 'form > button.pay',
    text: 'Pay now',
    html: '<button class="pay">',
    url: 'http://127.0.0.1:8001/cart',
    title: 'Cart',
    x: 0,
    y: 0,
    width: 10,
    height: 10,
    request: null,
    ...fields,
});
const comment = (text: string, fields: Partial<PickedElement> = {}, picture: PageComment['picture'] = null): PageComment => ({ element: element(fields), text, picture });

test('a page wider than the pane is drawn smaller, and fills the pane’s height', () => {
    expect(logic.WIDTHS.map(({ width }) => logic.deviceAt(width))).toEqual(['desktop', 'phone', 'tablet', 'desktop']);
    expect(logic.pointScale(0.5, { zoom: 0.4 }), 'a page zoomed out to fit a phone').toBeCloseTo(0.2);
    expect(logic.pointScale(0.5, null)).toBe(0.5);
    expect(logic.layout(null, { width: 500, height: 700 })).toStrictEqual({ width: 500, height: 700, scale: 1 });
    expect(logic.layout(1280, { width: 640, height: 700 })).toStrictEqual({ width: 1280, height: 1400, scale: 0.5 });
    expect(logic.layout(390, { width: 640, height: 700 }), 'a phone isn’t blown up').toStrictEqual({ width: 390, height: 700, scale: 1 });
});

test('letters are typed on the page, and one typed with ⌥ comes as the character itself', () => {
    expect(logic.keyInputs(key('A', { shiftKey: true }), true)).toMatchObject([{ kind: 'key', down: true, text: 'A', modifiers: 8 }]);
    expect(logic.keyInputs(key('@', { altKey: true }), true), '@ on AZERTY').toMatchObject([{ text: '@', modifiers: 0 }]);
    expect(logic.keyInputs(key('a'), false)).toMatchObject([{ down: false, text: '' }]);
    expect(logic.keyInputs(key('Enter'), true)).toMatchObject([{ text: '\r' }]);
    expect(logic.keyInputs(key('Tab'), true)).toMatchObject([{ key: 'Tab', text: '' }]);
});

test('⌘ keys that edit text go to the page, and Vixen keeps its own shortcuts', () => {
    expect(logic.keyInputs(key('a', { metaKey: true }), true)).toMatchObject([{ down: true, commands: ['selectAll'] }, { down: false }]);
    expect(logic.keyInputs(key('Z', { metaKey: true, shiftKey: true }), true)).toMatchObject([{ commands: ['redo'] }, {}]);
    expect(logic.keyInputs(key('ArrowLeft', { altKey: true }), true)).toMatchObject([{ commands: ['moveWordLeft'] }]);
    expect(logic.keyInputs(key('k', { metaKey: true }), true)).toBe(null);
    expect(logic.keyInputs(key('v', { metaKey: true }), true), 'pasting brings its own text').toBe(null);
});

test('a character being composed is left to macOS', () => {
    expect(logic.keyInputs(key('Dead'), true)).toBe(null);
    expect(logic.keyInputs(key('e', { isComposing: true }), true)).toBe(null);
    expect(logic.keyInputs(key('e', { keyCode: 229 }), true)).toBe(null);
});

test('moves and scrolling pile up as one step, but never past a click', () => {
    const steps = [mouse(1), mouse(2), mouse(2, 'down', 1), mouse(3, 'move', 1), mouse(4, 'move', 1), mouse(4, 'up'), wheel(10), wheel(5)];
    expect(steps.reduce(logic.queued, [])).toStrictEqual([mouse(2), mouse(2, 'down', 1), mouse(4, 'move', 1), mouse(4, 'up'), wheel(15)]);
});

test('inputs go one batch at a time in the order they were made, and a failed batch holds up none', async () => {
    const sent: PageInput[][] = [];
    const waiting: ((failed: boolean) => void)[] = [];
    const input = logic.inOrder((inputs) => {
        sent.push(inputs);
        return new Promise<void>((done, fail) => waiting.push((failed) => (failed ? fail(new Error('gone')) : done())));
    });
    input(mouse(1, 'down', 1));
    input(mouse(1, 'up'));
    input({ kind: 'text', text: 'a' });
    expect(sent, 'the rest waits').toStrictEqual([[mouse(1, 'down', 1)]]);
    waiting[0]?.(true);
    await expect.poll(() => sent.length).toBe(2);
    expect(sent[1]).toStrictEqual([mouse(1, 'up'), { kind: 'text', text: 'a' }]);
});

test('an address leaves out only what Vixen adds again', () => {
    expect(logic.shortAddress('http://127.0.0.1:8001/')).toBe('127.0.0.1:8001');
    expect(logic.shortAddress('http://shop.test/cart?a=1')).toBe('shop.test/cart?a=1');
    expect(logic.shortAddress('https://example.com/')).toBe('example.com');
    expect(logic.shortAddress('http://example.com/a'), 'https would be another page').toBe('http://example.com/a');
    expect(logic.shortAddress('https://shop.test/a')).toBe('https://shop.test/a');
});

test('comments on the page go to the agent with what finds each element', () => {
    const picture = { media_type: 'image/jpeg', data: 'x' };
    const message = logic.commentsMessage([comment(' Make it green ', {}, picture), comment('Too long', { text: '', html: '<p title="`a`">', request: 'r7' })]);
    expect(message).toContain('1. Make it green\n   - Element: `<button class="pay">`, which says “Pay now”\n   - Selector: `form > button.pay`');
    expect(message).toContain('Outlined in picture 1');
    expect(message, 'backticks on the page can’t end the code').toContain('``<p title="`a`">``');
    expect(message).toContain('request_read with id `r7`');
});

test('a message carries six pictures at most, and says which comment each belongs to', () => {
    const comments = Array.from({ length: 8 }, (_, index) => comment(`c${index}`, {}, index === 1 ? null : { media_type: 'image/jpeg', data: String(index) }));
    const { pictures, numbers } = logic.picturesOf(comments);
    expect(pictures.map(({ data }) => data)).toStrictEqual(['0', '2', '3', '4', '5', '6']);
    expect(numbers).toStrictEqual([1, null, 2, 3, 4, 5, 6, null]);
});
