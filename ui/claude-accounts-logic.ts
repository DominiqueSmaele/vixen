// The user's Claude accounts: what is known of each one's limit, and which ones a task the limit
// stopped can go on on. Free of the DOM.

import type { AgentView } from './rust/AgentView.ts';
import type { ClaudeAccount } from './rust/ClaudeAccount.ts';
import type { ClaudeSignIn } from './rust/ClaudeSignIn.ts';
import { usageMeters } from './settings-logic.ts';

type Limited = Pick<AgentView, 'limit_wait' | 'archived' | 'claude_account'>;

/**
 * Until when the plan of `account` (null or empty: the default one) is known to be used up, in
 * Unix seconds: what Rust kept of it, or a task on it that waits for the reset. Null when it isn't.
 */
export function limitedUntil(account: string | null, agents: Limited[], accounts: ClaudeAccount[], nowSeconds: number): number | null {
    const id = account ?? '';
    const waits = agents.filter((agent) => !agent.archived && (agent.claude_account ?? '') === id && agent.limit_wait?.whole_plan).map((agent) => agent.limit_wait?.until ?? 0);
    const until = Math.max(0, accounts.find((known) => known.id === id)?.limited_until ?? 0, ...waits);
    return until > nowSeconds ? until : null;
}

/** What is known of an account's usage, in a few words. */
export function usageText(account: Pick<ClaudeAccount, 'usage'>, nowSeconds: number): string {
    const meters = usageMeters(account.usage, nowSeconds);
    return meters.length ? meters.map((meter) => `${meter.label} ${meter.percent}%`).join(' · ') : 'Usage not known yet';
}

/** The account a task runs on, when that isn't the default one or another program's. */
export function accountName(agent: Pick<AgentView, 'claude_account' | 'runtime'>, accounts: ClaudeAccount[]): string | null {
    if (!agent.claude_account || (agent.runtime && agent.runtime !== 'claude_code')) return null;
    return accounts.find((account) => account.id === agent.claude_account)?.name ?? 'Removed account';
}

/** An account a stopped task can go on on; a disabled one says why it can't. */
export type AccountChoice = { id: string; name: string; label: string; disabled: boolean };

/** The other signed-in accounts for a stopped task, with what is known of their usage. */
export function accountChoices(agent: Pick<AgentView, 'claude_account'>, agents: Limited[], accounts: ClaudeAccount[], signIns: ClaudeSignIn[], now = new Date()): AccountChoice[] {
    const seconds = now.getTime() / 1000;
    const current = agent.claude_account ?? '';
    // Accounts with one sign-in share its limit. Each names the first of them.
    const signInOf = (account: ClaudeAccount) => signIns.find((signIn) => signIn.id === account.id)?.same_as ?? account.name;
    const own = accounts.find((account) => account.id === current);
    return accounts
        .filter((account) => account.id !== current && signIns.some((signIn) => signIn.id === account.id && signIn.signed_in))
        .map((account) => {
            const choice = (detail: string, disabled: boolean) => ({ id: account.id, name: account.name, label: `${account.name} · ${detail}`, disabled });
            if (own && signInOf(own) === signInOf(account)) return choice('Same sign-in, same limit', true);
            const until = limitedUntil(account.id, agents, accounts, seconds);
            return until === null ? choice(usageText(account, seconds), false) : choice(`At its limit until ${timeOf(until, now)}`, true);
        });
}

function timeOf(seconds: number, now: Date): string {
    const at = new Date(seconds * 1000);
    const time = at.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    return at.toDateString() === now.toDateString() ? time : `${at.toLocaleDateString([], { weekday: 'long' })} ${time}`;
}

/** What Settings says under an account: how it's signed in, and what's known of its usage. */
export function accountStatus(account: ClaudeAccount, signIn: ClaudeSignIn | undefined, nowSeconds: number): string {
    if (!signIn) return 'Checking the sign-in…';
    if (!signIn.signed_in) return 'Not signed in.';
    if (signIn.same_as) return `Same sign-in as “${signIn.same_as}”, so it shares that limit.`;
    return [signIn.plan, signIn.email, account.usage ? usageText(account, nowSeconds) : ''].filter(Boolean).join(' · ') || 'Signed in';
}
