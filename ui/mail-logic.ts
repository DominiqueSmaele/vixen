// Pure helpers for the mail view's checks: no DOM, no Tauri, so they can be tested without a browser.
import type { Issue } from './rust/Issue.ts';
import type { LinkCheck } from './rust/LinkCheck.ts';
import type { MailSummary } from './rust/MailSummary.ts';

/** One inbox in the picker. `value` is the project's name, or '' for apps that didn't sign in. */
export type Inbox = { value: string; label: string; unread: number };

/** The label for mail from apps that didn't sign in. */
const NO_INBOX = 'Other apps';

/** The inboxes the mail is in, named by project, with apps that didn't sign in last. */
function inboxes(mails: MailSummary[]): Inbox[] {
    const found = new Map<string, Inbox>();
    for (const mail of mails) {
        const value = mail.inbox ?? '';
        const inbox = found.get(value) ?? { value, label: value || NO_INBOX, unread: 0 };
        if (!mail.read) inbox.unread += 1;
        found.set(value, inbox);
    }
    return [...found.values()].sort((a, b) => Number(a.value === '') - Number(b.value === '') || a.label.localeCompare(b.label));
}

/** Whether `mail` shows when `picked` is chosen; null shows every inbox. */
function inInbox(mail: MailSummary, picked: string | null): boolean {
    return picked === null || (mail.inbox ?? '') === picked;
}

/** The mails whose body says `query`, by id. */
export type BodyHits = { query: string; ids: Set<string> };

/**
 * The mails a search finds, in the order they came: by sender, recipient, subject or preview,
 * and by the rest of the body once `hits` has the answer to this very search.
 */
function searchMails(mails: MailSummary[], search: string, hits: BodyHits | null): MailSummary[] {
    const query = search.trim().toLowerCase();
    if (!query) return mails;
    const inBody = hits?.query === search ? hits.ids : null;
    return mails.filter((mail) => inBody?.has(mail.id) || [mail.from, mail.subject, mail.preview, ...mail.to].some((field) => field.toLowerCase().includes(query)));
}

/** What the picker's button says. */
function inboxLabel(picked: string | null): string {
    if (picked === null) return 'All inboxes';
    return picked || NO_INBOX;
}

/** One row of the Links tab. */
export type LinkRow = { url: string; state: 'unchecked' | LinkCheck['state']; label: string; note: string };

const LABELS: Record<LinkRow['state'], string> = { unchecked: '', works: 'Works', broken: 'Broken', skipped: 'Skipped' };

/** The mail's links with how each fared, if they were checked. */
function linkRows(links: string[], checks: LinkCheck[] | undefined): LinkRow[] {
    return links.map((url) => {
        const check = checks?.find((candidate) => candidate.url === url);
        if (!check) return { url, state: 'unchecked', label: '', note: '' };
        const label = check.status && check.state !== 'skipped' ? `${LABELS[check.state]} · ${check.status}` : LABELS[check.state];
        return { url, state: check.state, label, note: check.note };
    });
}

/** One sentence on how the links fared, or what to do before they're checked. */
function linkSummary(links: string[], checks: LinkCheck[] | undefined): string {
    if (!links.length) return 'This mail has no links.';
    if (!checks) return `${links.length === 1 ? '1 link' : `${links.length} links`}. Check them to see if they open.`;
    const count = (state: LinkCheck['state']) => checks.filter((check) => check.state === state).length;
    const [works, broken, skipped] = [count('works'), count('broken'), count('skipped')];
    const parts = [broken ? `${broken} broken` : '', works ? `${works} working` : '', skipped ? `${skipped} skipped` : ''].filter(Boolean);
    if (!broken && !skipped) return works === 1 ? 'The link works.' : `All ${works} links work.`;
    return `${parts.join(', ')}.`;
}

/** Whether some links were left alone because opening them could use them up. */
function hasSkippedOneTime(checks: LinkCheck[] | undefined): boolean {
    return !!checks?.some((check) => check.state === 'skipped' && check.note.includes('one-time'));
}

/** One sentence above the mail-app findings. */
function issueSummary(issues: Issue[], hasHtml: boolean): string {
    if (!hasHtml) return 'A plain-text mail looks the same in every mail app.';
    if (!issues.length) return 'No known problems in Gmail, Outlook or Apple Mail.';
    return issues.length === 1 ? '1 thing some mail apps show differently:' : `${issues.length} things some mail apps show differently:`;
}

/** How the preview shows a mail: as written, or darkened the way a mail app does it. */
type Scheme = 'light' | 'apple' | 'gmail';

const SCHEMES: { id: Scheme; label: string; help: string }[] = [
    { id: 'light', label: 'Light', help: 'As written, in light mode' },
    { id: 'apple', label: 'Apple Mail', help: 'Apple Mail in dark mode: dark page, light text, your dark styles' },
    { id: 'gmail', label: 'Gmail', help: 'Gmail’s app in dark mode: colours inverted, dark styles ignored' },
];

// The mail's own `prefers-color-scheme` queries, made to say what the app being imitated would.
const DARK_QUERY = /\(\s*prefers-color-scheme\s*:\s*dark\s*\)/gi;
const LIGHT_QUERY = /\(\s*prefers-color-scheme\s*:\s*light\s*\)/gi;
/** A media feature that always matches, and one that never does (a negative width is invalid). */
const ALWAYS = '(min-width: 0px)';
const NEVER = '(max-width: -1px)';

/**
 * A mail's HTML as a mail app in dark mode would show it. The preview follows Vixen's own
 * appearance otherwise, so even Light pins the mail's colour-scheme queries to light.
 */
function darkenedHtml(html: string, scheme: Scheme): string {
    const dark = scheme === 'apple';
    // Gmail ignores the mail's dark styles: it inverts what's there.
    const queries = html.replace(DARK_QUERY, dark ? ALWAYS : NEVER).replace(LIGHT_QUERY, dark ? NEVER : ALWAYS);
    if (scheme === 'light') return `<style>:root{color-scheme:light}</style>${queries}`;
    if (scheme === 'apple') {
        // First, so the mail's own colours win where it sets them.
        return `<style>:root{color-scheme:dark}html,body{background-color:#1e1e1e;color:#f2f2f7}a{color:#4aa3ff}</style>${queries}`;
    }
    // Last, so it applies over everything: invert all, then turn pictures back.
    const invert = 'filter:invert(1) hue-rotate(180deg)';
    return `${queries}<style>:root{color-scheme:light;background:#fff;${invert}}img,picture,video,svg,[style*="background-image"]{${invert}}</style>`;
}

/** A policy that lets no script in the mail run (no `<script>`, `onclick=` or `javascript:` link) and no frame load in it. */
const LOCKED = `<meta http-equiv="Content-Security-Policy" content="script-src 'none'; frame-src 'none'">`;
const LEADING_DOCTYPE = /^\uFEFF?\s*<!doctype[^>]*>/i;
// Every `http-equiv`, wherever it is, so no quoting trick can keep a `<meta http-equiv="refresh">` working.
const HTTP_EQUIV = /\bhttp-equiv\b/gi;

/**
 * What the mail's preview frame shows: the mail as the scheme darkens it, locked down. The
 * preview's sandbox has to allow scripts, because WebKit runs no event listener in a document
 * sandboxed without them, not even Vixen's own that open its links. So the lock does what the
 * sandbox did: a policy that runs none of the mail's scripts, first, before anything the mail
 * says (only a doctype goes before it, so the mail keeps its rendering mode); and the mail's
 * `http-equiv`s made inert, because a sandbox that allows scripts obeys a meta refresh, which
 * could reload the preview without end. Charset and compatibility metas mean nothing here.
 */
function previewHtml(html: string, scheme: Scheme): string {
    const shown = darkenedHtml(html.replace(HTTP_EQUIV, 'data-inert-http-equiv'), scheme);
    const doctype = LEADING_DOCTYPE.exec(shown)?.[0] ?? '';
    return `${doctype}${LOCKED}${shown.slice(doctype.length)}`;
}

/** The place a link inside the mail points to, such as `top` for `#top`, or null for a link that leaves the mail. */
function anchorName(href: string | null): string | null {
    if (!href?.startsWith('#')) return null;
    try {
        return decodeURIComponent(href.slice(1));
    } catch {
        return href.slice(1);
    }
}

/** The bare address in a header's recipient, such as `ada@example.com` in `Ada <Ada@Example.com>`, lowercased to compare. */
function bareAddress(recipient: string): string {
    const bracketed = /<([^<>]*)>\s*$/.exec(recipient);
    return (bracketed ? bracketed[1] : recipient).trim().toLowerCase();
}

/** Who the mail was sent to without being named in To or Cc: its Bcc recipients, as the envelope has them. */
function bccRecipients(envelope: string[], to: string[], cc: string[]): string[] {
    const named = new Set([...to, ...cc].map(bareAddress));
    return envelope.filter((address) => !named.has(bareAddress(address)));
}

export { anchorName, bccRecipients, issueSummary, inboxes, inInbox, inboxLabel, linkRows, linkSummary, hasSkippedOneTime, darkenedHtml, previewHtml, searchMails, SCHEMES };
export type { Scheme };
