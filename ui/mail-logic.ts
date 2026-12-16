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
    if (!issues.length) return 'Vixen found none of the well-known problems in Gmail, Outlook and Apple Mail. Send it to a real inbox to be sure.';
    return issues.length === 1 ? '1 thing some mail apps show differently:' : `${issues.length} things some mail apps show differently:`;
}

export { issueSummary, inboxes, inInbox, inboxLabel, linkRows, linkSummary, hasSkippedOneTime };
