// The commands a message box offers after a slash: what's being typed, which commands match it
// and what picking one does. No DOM here; commands.ts draws the menu.

import { sends, type Press, type SendWith } from './sending-logic.ts';
import type { ChatCommand } from './rust/ChatCommand.ts';

/** What Vixen does itself for a command, instead of telling the agent. */
export type OwnAction = 'skills' | 'model' | 'plan' | 'side';

/** Vixen's own commands, for what a coding CLI has its own screens for. */
const OWN: { name: string; description: string; hint?: string; action: OwnAction }[] = [
    { name: 'skills', description: 'Find a skill to run', action: 'skills' },
    { name: 'model', description: 'Pick the model, effort and permissions', action: 'model' },
    { name: 'effort', description: 'Pick how hard the agent thinks', action: 'model' },
    { name: 'plan', description: 'Plan first, or stop planning', action: 'plan' },
    { name: 'btw', description: 'Ask beside this task without interrupting it', hint: '[question]', action: 'side' },
];

/** What's being typed after the slash. */
export type Query = { text: string; skillsOnly: boolean };

/** What the menu does with a key. */
export type MenuKey = 'next' | 'previous' | 'complete' | 'run' | 'close';

/**
 * The command being typed in a message, or null when none is: the slash starts the message and
 * the caret is still in the name after it. `/skills` and what follows it finds among skills only.
 */
export function commandQuery(text: string, caret: number): Query | null {
    if (!text.startsWith('/') || caret < 1) return null;
    const skills = /^\/skills(?:\s+(\S*))?$/.exec(text);
    if (skills) return { text: skills[1] ?? '', skillsOnly: true };
    const name = /^\/([^\s/]*)$/.exec(text);
    return name ? { text: name[1], skillsOnly: false } : null;
}

/** Vixen's own commands and the agent's, each name once. A new task has nothing to ask beside yet. */
export function allCommands(commands: ChatCommand[], inTask = true): ChatCommand[] {
    const own = OWN.filter(({ action }) => inTask || action !== 'side').map(({ name, description, hint = '' }): ChatCommand => ({
        name,
        description,
        argument_hint: hint,
        kind: 'command',
    }));
    const taken = new Set(OWN.map((command) => command.name));
    return [...own, ...commands.filter((command) => !taken.has(command.name))];
}

/** How well a command's name fits what's typed: lower is better, null not at all. */
function rank(command: ChatCommand, typed: string): number | null {
    const name = command.name.toLowerCase();
    if (name === typed) return 0;
    if (name.startsWith(typed)) return 1;
    // A plugin's skill is also known by what follows the plugin's name.
    if (name.split(/[:_.-]/).some((part) => part.startsWith(typed))) return 2;
    if (name.includes(typed)) return 3;
    return typed.length > 2 && command.description.toLowerCase().includes(typed) ? 4 : null;
}

/** The commands that match what's typed, the best first; commands go before skills as good. */
export function matching(commands: ChatCommand[], query: Query): ChatCommand[] {
    const typed = query.text.toLowerCase();
    return commands
        .filter((command) => !query.skillsOnly || command.kind === 'skill')
        .map((command, index) => ({ command, index, rank: rank(command, typed) }))
        .filter((found): found is { command: ChatCommand; index: number; rank: number } => found.rank !== null)
        .toSorted((a, b) => a.rank - b.rank || Number(a.command.kind === 'skill') - Number(b.command.kind === 'skill') || a.index - b.index)
        .map(({ command }) => command);
}

/** The question in a `/btw` message, empty when it has none, or null for any other message. */
export function sideQuestion(message: string): string | null {
    const typed = /^\/btw(?:\s+([\s\S]*))?$/.exec(message.trim());
    return typed ? (typed[1] ?? '') : null;
}

/** What Vixen does itself for a whole message, or null when it goes to the agent. */
export function ownAction(message: string): OwnAction | null {
    const text = message.trim();
    if (/^\/skills(\s+\S*)?$/.test(text)) return 'skills';
    if (sideQuestion(text) !== null) return 'side';
    return OWN.find((command) => text === `/${command.name}`)?.action ?? null;
}

/**
 * Whether Enter runs a picked command at once. One that takes more, and a skill, which mostly
 * does, is put in the message first, unless its name was typed whole.
 */
export function runsAtOnce(command: ChatCommand, message: string): boolean {
    if (message.trim() === `/${command.name}`) return true;
    return command.kind === 'command' && !command.argument_hint;
}

/**
 * What a key does while the menu shows `count` commands, or null for a key it leaves alone. When
 * ⌘Enter sends messages it runs a command too, and Enter only puts one in the message.
 */
export function menuKey(press: Press, count: number, sendWith: SendWith = 'enter'): MenuKey | null {
    if (sendWith === 'command_enter' && press.key === 'Enter') {
        if (sends(press, sendWith)) return count ? 'run' : null;
        return count && !press.shiftKey && !press.metaKey && !press.ctrlKey && !press.altKey ? 'complete' : null;
    }
    if (press.shiftKey || press.metaKey || press.ctrlKey || press.altKey) return null;
    if (press.key === 'Escape') return 'close';
    if (!count) return null;
    const keys: Record<string, MenuKey> = { ArrowDown: 'next', ArrowUp: 'previous', Tab: 'complete', Enter: 'run' };
    return keys[press.key] ?? null;
}
