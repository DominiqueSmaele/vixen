// Side conversations: which agents are one, what they spend and what their overlay says. No DOM
// here; side.ts draws them.

import type { AgentView } from './rust/AgentView.ts';

/** The tasks for the task list, and the side conversations that show over their task. */
export function splitSides(agents: AgentView[]): { tasks: AgentView[]; sides: AgentView[] } {
    return { tasks: agents.filter((agent) => !agent.side_of), sides: agents.filter((agent) => agent.side_of) };
}

/** The side conversation beside a task, if it has one. */
export function sideBeside(sides: AgentView[], taskId: string | null | undefined): AgentView | null {
    return sides.find((side) => side.side_of === taskId) ?? null;
}

/** A task's spending and limit, with what its side conversation spent: that counts towards it. */
export function withSides<T extends Pick<AgentView, 'id' | 'cost_usd' | 'budget_usd'>>(task: T, sides: AgentView[]): T {
    const beside = sides.filter((side) => side.side_of === task.id).reduce((sum, side) => sum + side.cost_usd, 0);
    return beside ? { ...task, cost_usd: task.cost_usd + beside } : task;
}

/** What a side conversation has for the user that they haven't seen, or null. */
export function sideNews(side: AgentView | null): 'Your side question needs approval' | 'Your side question has an answer' | null {
    if (side?.status === 'needs_you') return 'Your side question needs approval';
    if (side?.unseen && side.status !== 'working') return 'Your side question has an answer';
    return null;
}

/** What the overlay says under the conversation: null when it only waits for a question. */
export function sideStanding(side: AgentView | null, asking: boolean, limitReached: boolean): 'working' | 'asks' | 'failed' | 'limit' | 'waits' | 'interrupted' | null {
    if (side?.status === 'needs_you') return 'asks';
    if (asking || side?.status === 'working' || side?.status === 'preparing' || side?.status === 'queued') return 'working';
    if (limitReached) return 'limit';
    if (side?.status === 'failed') return 'failed';
    if (side?.limit_wait) return 'waits';
    return side?.interrupted ? 'interrupted' : null;
}
