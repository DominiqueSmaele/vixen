// The daily and weekly spending limits over all agents: the amounts Settings offers and takes,
// and what a task says while one of them holds it. No DOM here.

import type { AgentView } from './rust/AgentView.ts';
import type { Reached } from './rust/Reached.ts';

/** The preferences that hold a limit for all agents. */
export type LimitKey = 'daily_limit' | 'weekly_limit';

/** What picking Custom… sends, which isn't an amount itself. */
export const CUSTOM = 'custom';

const PRESETS: Record<LimitKey, string[]> = {
    daily_limit: ['10', '20', '50', '100'],
    weekly_limit: ['50', '100', '200', '500'],
};
const HIGHEST = 1_000_000;

export const AMOUNT_PROBLEM = 'Use an amount from $0.01 to $1,000,000, such as 25 or 7.50.';

export function isLimitKey(key: string | undefined): key is LimitKey {
    return key === 'daily_limit' || key === 'weekly_limit';
}

/** The amounts to pick from: the user's own is one of them once it's set. */
export function limitOptions(key: LimitKey, value: string): { value: string; label: string }[] {
    const amounts = value && !PRESETS[key].includes(value) ? [...PRESETS[key], value].sort((a, b) => Number(a) - Number(b)) : PRESETS[key];
    return [{ value: '', label: 'No limit' }, ...amounts.map((amount) => ({ value: amount, label: `$${amount}` })), { value: CUSTOM, label: 'Custom…' }];
}

/** A typed amount as it's saved, such as "7.50" for "$7,50"; null when it isn't one. */
export function parseAmount(typed: string): string | null {
    const found = /^\$?\s*(\d{1,7})(?:[.,](\d{1,2}))?$/.exec(typed.trim());
    if (!found) return null;
    const [, dollars, cents = ''] = found;
    const amount = Number(`${dollars}.${cents || '0'}`);
    if (amount <= 0 || amount > HIGHEST) return null;
    return Number(cents) ? `${Number(dollars)}.${cents.padEnd(2, '0')}` : String(Number(dollars));
}

/** Which limit is used up, such as "The daily limit of $20 is reached." */
export function reachedLabel({ period, limit_usd }: Reached): string {
    const amount = Number.isInteger(limit_usd) ? String(limit_usd) : limit_usd.toFixed(2);
    return `The ${period === 'day' ? 'daily' : 'weekly'} limit of $${amount} is reached.`;
}

/**
 * What a task that isn't at work says about the limit for all agents; null when that has nothing
 * to do with it. `offer` when the user can go on anyway. A task that spent its `ownLimit` too
 * only goes on once that is raised, so then it says that instead.
 */
export function limitLine(
    agent: Pick<AgentView, 'status' | 'after' | 'limit_wait'>,
    reached: Reached | null | undefined,
    ownLimit = false,
): { text: string; offer: boolean } | null {
    if (!['queued', 'idle', 'failed'].includes(agent.status)) return null;
    // It waits for another task, or for Claude, first.
    if (agent.status === 'queued' && agent.after) return null;
    if (agent.limit_wait && !agent.limit_wait.spending) return null;
    if (reached) return { text: reachedLabel(reached), offer: true };
    return agent.limit_wait?.spending && !ownLimit ? { text: 'Held by the spending limit. Goes on in a moment.', offer: false } : null;
}
