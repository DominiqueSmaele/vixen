import { expect, test } from 'vitest';
import type { LinkCheck } from '../rust/LinkCheck.ts';
import * as logic from '../mail-logic.ts';

const check = (url: string, state: LinkCheck['state'], status: number | null = null, note = ''): LinkCheck => ({ url, state, status, note });

test('links show how they fared once checked', () => {
    const links = ['https://shop.test/orders', 'https://shop.test/gone', 'https://shop.test/password/reset/abc'];
    expect(logic.linkRows(links, undefined).map((row) => row.state)).toStrictEqual(['unchecked', 'unchecked', 'unchecked']);
    const checks = [
        check(links[0], 'works', 200),
        check(links[1], 'broken', 404, 'It answered 404 Not Found.'),
        check(links[2], 'skipped', null, 'Looks like a one-time link; opening it could use it up.'),
    ];
    expect(logic.linkRows(links, checks).map((row) => row.label)).toStrictEqual(['Works · 200', 'Broken · 404', 'Skipped']);
    expect(logic.linkSummary(links, checks)).toBe('1 broken, 1 working, 1 skipped.');
    expect(logic.hasSkippedOneTime(checks)).toBe(true);
});

test('the summary says what to do before a check and when all is well', () => {
    expect(logic.linkSummary([], undefined)).toBe('This mail has no links.');
    expect(logic.linkSummary(['a', 'b'], undefined)).toBe('2 links. Check them to see if they open.');
    expect(logic.linkSummary(['a', 'b'], [check('a', 'works', 200), check('b', 'works', 301)])).toBe('All 2 links work.');
    expect(logic.linkSummary(['a'], [check('a', 'works', 200)])).toBe('The link works.');
    expect(logic.hasSkippedOneTime([check('mailto:x', 'skipped', null, 'Not a web address.')])).toBe(false);
});
