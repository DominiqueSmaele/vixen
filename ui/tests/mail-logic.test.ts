import { expect, test } from 'vitest';
import type { LinkCheck } from '../rust/LinkCheck.ts';
import type { MailSummary } from '../rust/MailSummary.ts';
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

const mail = (inbox: string | null, read = false): MailSummary => ({
    id: Math.random().toString(),
    from: 'shop@example.com',
    to: [],
    envelope_to: [],
    subject: 'Hi',
    preview: '',
    received_at: '2026-12-16T10:00:00Z',
    size: 1,
    has_attachments: false,
    read,
    smtp_user: inbox,
    inbox,
});

test('inboxes are named by project with apps that did not sign in last', () => {
    const mails = [mail(null), mail('shop'), mail('blog', true), mail('shop', true)];
    expect(logic.inboxes(mails)).toStrictEqual([
        { value: 'blog', label: 'blog', unread: 0 },
        { value: 'shop', label: 'shop', unread: 1 },
        { value: '', label: 'Other apps', unread: 1 },
    ]);
    expect(mails.filter((candidate) => logic.inInbox(candidate, 'shop'))).toHaveLength(2);
    expect(mails.filter((candidate) => logic.inInbox(candidate, ''))).toHaveLength(1);
    expect(mails.filter((candidate) => logic.inInbox(candidate, null))).toHaveLength(4);
    expect([logic.inboxLabel(null), logic.inboxLabel(''), logic.inboxLabel('shop')]).toStrictEqual(['All inboxes', 'Other apps', 'shop']);
});

test('the mail apps tab says what it found and what to do when it found nothing', () => {
    const issue = { title: 'Web fonts', detail: 'Gmail shows a fallback font.' };
    expect(logic.issueSummary([], false)).toBe('A plain-text mail looks the same in every mail app.');
    expect(logic.issueSummary([], true)).toContain('Send it to a real inbox to be sure.');
    expect(logic.issueSummary([issue], true)).toBe('1 thing some mail apps show differently:');
    expect(logic.issueSummary([issue, issue], true)).toBe('2 things some mail apps show differently:');
});
