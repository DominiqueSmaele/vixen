// What Vixen says about its own updates: the notice in the sidebar, the result of Check Now
// on the Settings page, and the warning before a restart stops agents. Pure: no DOM, no Tauri.

import type { AgentStatus } from './rust/AgentStatus.ts';
import type { UpdateStatus } from './rust/UpdateStatus.ts';

/** What the sidebar's update notice shows; null hides it. */
export type UpdateNotice = {
    text: string;
    /** The release's notes, or what the button does when it has none. */
    tooltip: string;
    button: string;
    /** The restart has been asked for: the button can't be pressed again. */
    busy: boolean;
};

/** The notice for a downloaded update, while it waits for a restart. */
export function updateNotice(status: UpdateStatus | null, restarting: boolean): UpdateNotice | null {
    const ready = status?.ready;
    if (!ready) return null;
    return {
        text: `Vixen ${ready.version} is ready`,
        tooltip: ready.notes.trim() || `Restart Vixen to update to ${ready.version}.`,
        button: restarting ? 'Restarting…' : 'Restart to Update',
        busy: restarting,
    };
}

/** What Check Now found: the newer version, or null when this one is the latest. */
export function checkResult(found: string | null): string {
    return found ? `Vixen ${found} is available. It downloads in the background.` : 'Vixen is up to date.';
}

/** How many agents a restart would interrupt: those in a turn, or setting one up. */
export function busyAgents(statuses: AgentStatus[]): number {
    return statuses.filter((status) => status === 'working' || status === 'needs_you' || status === 'preparing').length;
}

/** The warning before restarting while agents work; null when none do. */
export function restartWarning(working: number): string | null {
    if (working <= 0) return null;
    if (working === 1) return '1 agent is working; restarting stops its turn. It picks up where it left off when you click Continue.';
    return `${working} agents are working; restarting stops their turns. They pick up where they left off when you click Continue.`;
}
