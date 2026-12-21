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
    expect(logic.issueSummary([], true)).toBe('No known problems in Gmail, Outlook or Apple Mail.');
    expect(logic.issueSummary([issue], true)).toBe('1 thing some mail apps show differently:');
    expect(logic.issueSummary([issue, issue], true)).toBe('2 things some mail apps show differently:');
});

test('a mail darkens the way Apple Mail and Gmail darken it', () => {
    const mail =
        '<style>.title{color:#111}@media (prefers-color-scheme: dark){.title{color:#eee}}@media screen and (prefers-color-scheme:light){.logo{display:block}}</style><h1 class="title">Hi</h1>';

    const apple = logic.darkenedHtml(mail, 'apple');
    expect(apple.startsWith('<style>:root{color-scheme:dark}'), 'a dark page, before the mail’s own colours').toBe(true);
    expect(apple).toContain('@media (min-width: 0px){.title{color:#eee}}');
    expect(apple, 'light-only styles stay off').toContain('@media screen and (max-width: -1px){.logo');

    const gmail = logic.darkenedHtml(mail, 'gmail');
    expect(gmail.endsWith('</style>') && gmail.lastIndexOf('invert(1)') > gmail.indexOf('<h1'), 'inverted after the mail, so it wins').toBe(true);
    expect(gmail, 'its dark styles are ignored').toContain('@media (max-width: -1px){.title{color:#eee}}');
    expect(gmail, 'pictures are turned back').toMatch(/img,picture,video,svg[^{]*\{filter:invert\(1\)/);

    const light = logic.darkenedHtml(mail, 'light');
    expect(light, 'light even when Vixen is dark').toContain('@media (max-width: -1px){.title{color:#eee}}');
    expect(light).toContain('@media screen and (min-width: 0px){.logo');
    expect(logic.SCHEMES.map((scheme) => scheme.id)).toEqual(['light', 'apple', 'gmail']);
});

test('a link to a place inside the mail is told apart from one that leaves it', () => {
    expect(logic.anchorName('#top')).toBe('top');
    expect(logic.anchorName('#')).toBe('');
    expect(logic.anchorName('#jos%C3%A9')).toBe('josé');
    expect(logic.anchorName('#%E0%A4%A')).toBe('%E0%A4%A');
    expect(logic.anchorName('https://shop.test/#top')).toBeNull();
    expect(logic.anchorName(null)).toBeNull();
});

test('Bcc recipients are the envelope’s addresses named in neither To nor Cc, whatever their case', () => {
    expect(logic.bccRecipients(['ada@example.com', 'boss@example.com'], ['Ada <ada@example.com>'], [])).toEqual(['boss@example.com']);
    expect(logic.bccRecipients(['ada@example.com'], ['Ada <Ada@Example.COM>'], []), 'case differs').toEqual([]);
    expect(logic.bccRecipients(['a@example.com'], ['ada@example.com'], []), 'a different address that contains it').toEqual(['a@example.com']);
    expect(logic.bccRecipients(['cc@example.com'], [], ['"Team, CC" <cc@example.com>'])).toEqual([]);
});
