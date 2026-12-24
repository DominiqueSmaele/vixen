// Vixen's keyboard shortcuts: which key does what, and the list ⌘/ shows. No DOM here.

export type Action =
    | 'new-task'
    | 'palette'
    | 'terminal'
    | 'agents'
    | 'mail'
    | 'services'
    | 'webhooks'
    | 'settings'
    | 'next-task'
    | 'previous-task'
    | 'stop'
    | 'focus-message'
    | 'find-task'
    | 'find-in-task'
    | 'pin-task'
    | 'plan-mode'
    | 'shortcuts';

/** The parts of a key press a shortcut depends on, as a KeyboardEvent has them. */
export type Press = { key: string; code?: string; metaKey: boolean; shiftKey: boolean; altKey: boolean; ctrlKey: boolean };

/** Every shortcut, in the order ⌘/ lists them. `keys` is how macOS writes it. */
export const SHORTCUTS: { action: Action; keys: string; label: string }[] = [
    { action: 'new-task', keys: '⌘N', label: 'New task' },
    { action: 'palette', keys: '⌘K', label: 'Start, open or find anything' },
    { action: 'focus-message', keys: '⌘L', label: 'Write a message' },
    { action: 'find-task', keys: '⌘F', label: 'Search tasks (in Mail and Webhooks: search them)' },
    { action: 'find-in-task', keys: '⇧⌘F', label: 'Find in the conversation' },
    { action: 'pin-task', keys: '⇧⌘P', label: 'Pin or unpin the task' },
    { action: 'previous-task', keys: '⌥⌘↑', label: 'Previous task' },
    { action: 'next-task', keys: '⌥⌘↓', label: 'Next task' },
    { action: 'stop', keys: '⌘.', label: 'Stop the agent' },
    { action: 'plan-mode', keys: '⇧Tab', label: 'Plan first, or not (in the message box)' },
    { action: 'terminal', keys: '⌘J', label: 'Show or hide the terminal' },
    { action: 'agents', keys: '⌘1', label: 'Tasks' },
    { action: 'mail', keys: '⌘2', label: 'Mail' },
    { action: 'services', keys: '⌘3', label: 'Services' },
    { action: 'webhooks', keys: '⌘4', label: 'Webhooks' },
    { action: 'settings', keys: '⌘,', label: 'Settings' },
    { action: 'shortcuts', keys: '⌘/', label: 'Keyboard shortcuts' },
];

/**
 * What a shortcut does while the keyboard is in the terminal: ⌘K clears it, as in macOS's
 * terminals, and ⌘. and ⌘F are the terminal's, so they don't stop the agent or search tasks.
 */
export function inTerminal(action: Action): Action | 'clear-terminal' | null {
    if (action === 'palette') return 'clear-terminal';
    if (action === 'stop' || action === 'find-task') return null;
    return action;
}

/** The keys of an action, as ⌘K and ⌘/ show them. */
export function keysOf(action: Action): string {
    return SHORTCUTS.find((shortcut) => shortcut.action === action)?.keys ?? '';
}

/**
 * What a key press does, or null if it isn't a shortcut. Every shortcut holds ⌘ and never
 * Control. ⌘⇧[ and ⌘⇧] also move between tasks, as they move between tabs in browsers;
 * they are read by the key's place, since Shift turns [ into { on most keyboards.
 */
export function actionFor(press: Press): Action | null {
    if (!press.metaKey || press.ctrlKey) return null;
    const key = press.key.length === 1 ? press.key.toLowerCase() : press.key;
    if (press.altKey) {
        if (press.shiftKey) return null;
        if (key === 'ArrowUp') return 'previous-task';
        if (key === 'ArrowDown') return 'next-task';
        return null;
    }
    if (press.shiftKey) {
        if (press.code === 'BracketLeft') return 'previous-task';
        if (press.code === 'BracketRight') return 'next-task';
        if (key === 'f') return 'find-in-task';
        if (key === 'p') return 'pin-task';
        return null;
    }
    const plain: Record<string, Action> = {
        n: 'new-task',
        k: 'palette',
        j: 'terminal',
        l: 'focus-message',
        f: 'find-task',
        '.': 'stop',
        '1': 'agents',
        '2': 'mail',
        '3': 'services',
        '4': 'webhooks',
        ',': 'settings',
        '/': 'shortcuts',
    };
    return plain[key] ?? null;
}

/** The task a step away from the selected one, in the sidebar's order; the first when none is selected. */
export function stepTask(ids: string[], selected: string | null | undefined, step: 1 | -1): string | null {
    if (!ids.length) return null;
    const at = selected ? ids.indexOf(selected) : -1;
    if (at < 0) return step === 1 ? ids[0] : (ids.at(-1) ?? null);
    return ids[Math.min(ids.length - 1, Math.max(0, at + step))];
}

/** Whether a key press in the message box switches Plan on or off: ⇧Tab, as in Claude Code. */
export function togglesPlan(press: Press): boolean {
    return press.key === 'Tab' && press.shiftKey && !press.metaKey && !press.altKey && !press.ctrlKey;
}

/** What a key does in the list of mail or webhooks. */
export type ListKey = 'next' | 'previous' | 'delete' | 'search';

/**
 * What a key press does in the list of mail or webhooks, or null. Only ⌘F holds a modifier:
 * ⌘K, ⌘J, ⌥⌘↓ and ⌘/ are shortcuts of their own and leave the selected item alone.
 */
export function listKeyFor(press: Press): ListKey | null {
    if (press.metaKey && !press.ctrlKey && !press.altKey && !press.shiftKey && press.key.toLowerCase() === 'f') return 'search';
    if (press.metaKey || press.ctrlKey || press.altKey) return null;
    const keys: Record<string, ListKey> = { ArrowDown: 'next', j: 'next', ArrowUp: 'previous', k: 'previous', Backspace: 'delete', Delete: 'delete', '/': 'search' };
    return keys[press.key] ?? null;
}
