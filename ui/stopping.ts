// Agents the user stopped that are still finishing up. An agent takes a moment to stop, so what
// shows it says so at once, and a second press does nothing.

import { call } from './app.ts';

/** How long until Stop is offered again, for an agent that didn't listen, in milliseconds. */
const PATIENCE = 10_000;

const stopping = new Map<string, ReturnType<typeof setTimeout>>();

export function isStopping(id: string): boolean {
    return stopping.has(id);
}

/** Agent `id` has stopped, or isn't going to. */
export function doneStopping(id: string): void {
    clearTimeout(stopping.get(id));
    stopping.delete(id);
}

/** Stop agent `id` once; `redraw` shows that it's stopping, and that it isn't any more. */
export async function stopAgent(id: string, redraw: () => void): Promise<void> {
    if (stopping.has(id)) return;
    const giveUp = () => {
        doneStopping(id);
        redraw();
    };
    stopping.set(id, setTimeout(giveUp, PATIENCE));
    redraw();
    try {
        await call('stop_agent', { id });
    } catch {
        // The toast says why.
        giveUp();
    }
}
