// Continuing every task that was interrupted when Vixen closed: which ones that is about, and
// what the sidebar and ⌘K say. No DOM here.

import { budgetState } from './agents-logic.ts';
import { heldBy } from './hold-logic.ts';
import type { Item } from './palette-logic.ts';
import type { AgentView } from './rust/AgentView.ts';

/** With one, its own Continue is enough. */
const WORTH_OFFERING = 2;

/**
 * How many tasks Continue all would have go on, when that's worth offering; 0 otherwise. Tasks
 * that can't, as they're on hold or over their limit, don't count: `spent` adds what was spent
 * beside a task to it.
 */
export function continuable(agents: AgentView[], spent: (agent: AgentView) => AgentView = (agent) => agent): number {
    const count = agents.filter(
        (agent) =>
            agent.interrupted &&
            agent.status === 'idle' &&
            !agent.archived &&
            !agent.side_of &&
            !agent.limit_wait &&
            !agent.waits_to_continue &&
            !heldBy(agent, agents) &&
            !budgetState(spent(agent))?.reached,
    ).length;
    return count >= WORTH_OFFERING ? count : 0;
}

/** What ⌘K offers for `count` interrupted tasks. */
export function continueItems(count: number): Item[] {
    if (!count) return [];
    return [
        {
            key: 'continue-all',
            group: 'Actions',
            label: `Continue all ${count} interrupted tasks`,
            hint: 'Vixen closed while they worked',
            shortcut: '',
            target: { kind: 'action', action: 'continue-all' },
        },
    ];
}
