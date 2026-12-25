// Tasks on hold: when a snooze can end, what a task on hold says, and whether one can be put on
// hold. No DOM here.

import type { AgentView } from './rust/AgentView.ts';
import type { OnHold } from './rust/OnHold.ts';

/** A time a task can be snoozed until. */
export type Snooze = { label: string; until: Date };

/** The hour a morning starts at, and an evening. */
const MORNING = 9;
const EVENING = 18;
const HOUR_MS = 3_600_000;

/** `days` after `now`, at `hour` on this Mac's clock, also when that changes for summer or winter. */
function dayAt(now: Date, days: number, hour: number): Date {
    return new Date(now.getFullYear(), now.getMonth(), now.getDate() + days, hour);
}

/** What Snooze offers now, soonest first: the evening only while it's over an hour away, and Monday unless that's tomorrow. */
export function snoozeChoices(now = new Date()): Snooze[] {
    const evening = dayAt(now, 0, EVENING);
    const toMonday = (8 - now.getDay()) % 7 || 7;
    return [
        { label: 'In 1 Hour', until: new Date(now.getTime() + HOUR_MS) },
        ...(evening.getTime() - now.getTime() > HOUR_MS ? [{ label: 'This Evening', until: evening }] : []),
        { label: 'Tomorrow Morning', until: dayAt(now, 1, MORNING) },
        ...(toMonday > 1 ? [{ label: 'Next Monday', until: dayAt(now, toMonday, MORNING) }] : []),
    ];
}

/** When a snooze ends, as "18:00", "tomorrow 09:00" or "Mon, Dec 21, 09:00". */
export function returnTime(until: Date, now = new Date()): string {
    const time = until.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    if (until.toDateString() === now.toDateString()) return time;
    if (until.toDateString() === dayAt(now, 1, 0).toDateString()) return `tomorrow ${time}`;
    return `${until.toLocaleDateString([], { weekday: 'short', month: 'short', day: 'numeric' })}, ${time}`;
}

/** What a task on hold says in the sidebar: when it comes back, if it does by itself. */
export function holdLabel(hold: OnHold, now = new Date()): string {
    if (!hold.until) return 'On hold';
    const when = returnTime(new Date(hold.until), now);
    return when.charAt(0).toUpperCase() + when.slice(1);
}

/** What a task on hold says above its message box. */
export function holdLine(hold: OnHold, now = new Date()): string {
    return hold.until ? `Snoozed until ${returnTime(new Date(hold.until), now)}.` : 'On hold until you bring it back.';
}

/** The task that `agent` is on hold with: itself, or the one at the top of its team. Null when it isn't. */
export function heldBy(agent: AgentView, agents: AgentView[]): AgentView | null {
    let top = agent;
    // At most every agent once, should they ever name each other as parents.
    for (let step = 0; step < agents.length; step++) {
        const parent = agents.find((candidate) => candidate.id === top.parent_id);
        if (!parent) break;
        top = parent;
    }
    return top.on_hold ? top : null;
}

/** Whether a task and the workers and reviewers going with it are all between turns, or not started yet. */
export function canHold(team: Pick<AgentView, 'status'>[]): boolean {
    return team.every((agent) => ['idle', 'failed', 'queued'].includes(agent.status));
}

/** Tasks on hold in the order they come back, then those without a time, the latest put aside first. */
export function byReturn(a: AgentView, b: AgentView): number {
    const time = (at: string | null | undefined) => (at ? Date.parse(at) : Infinity);
    const [first, second] = [time(a.on_hold?.until), time(b.on_hold?.until)];
    if (first !== second) return first - second;
    return Date.parse(b.on_hold?.at ?? b.updated_at) - Date.parse(a.on_hold?.at ?? a.updated_at);
}
