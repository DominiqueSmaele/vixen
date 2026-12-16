// Pure helpers for the mail view's checks: no DOM, no Tauri, so they can be tested without a browser.
import type { LinkCheck } from './rust/LinkCheck.ts';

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

export { linkRows, linkSummary, hasSkippedOneTime };
