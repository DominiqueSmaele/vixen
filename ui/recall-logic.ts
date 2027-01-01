// Stepping with ↑ and ↓ through the messages the user sent earlier in a task, as in a terminal:
// which messages count, and what a key puts in the message box. No DOM here; agents.ts holds the
// box.

import type { AgentView } from './rust/AgentView.ts';
import type { Entry } from './rust/Entry.ts';

/** A message being recalled: the task's messages when stepping began, and the one shown. */
export type Recall = { taskId: string; messages: string[]; at: number };

/** The parts of a key press that matter here, as a KeyboardEvent has them. */
export type Press = { key: string; shiftKey: boolean; metaKey: boolean; ctrlKey: boolean; altKey: boolean; isComposing: boolean };

/**
 * How messages start that Vixen wrote. Only for conversations from before `typed_by_user` was
 * kept: these texts are as those versions wrote them, so they don't follow later changes.
 */
const WRITTEN_BY_VIXEN = [
    '[Vixen] ',
    '[Check] ',
    '[GitHub] ',
    'A reviewer looked at your changes',
    'Vixen was closed while you were working, so your last turn stopped part-way.',
    'Your last turn stopped with an error. Try again.',
    'Your Claude limit stopped your last turn part-way.',
    'Vixen moved you to the Claude account “',
    'Look at the attached image.',
];

/** Whether the user typed this message. In older conversations of workers and reviewers nobody can tell, so none counts. */
export function typedByUser(entry: Entry & { kind: 'user' }, role: AgentView['role']): boolean {
    if (typeof entry.typed_by_user === 'boolean') return entry.typed_by_user;
    return role !== 'worker' && role !== 'reviewer' && !WRITTEN_BY_VIXEN.some((start) => entry.text.startsWith(start));
}

/** The messages the user typed in a task, the oldest first, with repeats in a row once. */
export function sentMessages(entries: Entry[], role: AgentView['role']): string[] {
    return (
        entries
            .filter((entry) => entry.kind === 'user')
            .filter((entry) => entry.text.trim() && typedByUser(entry, role))
            // As a text box gives them back, so a recalled message is recognized as unedited.
            .map((entry) => entry.text.replaceAll(/\r\n?/g, '\n'))
            .filter((text, index, all) => text !== all[index - 1])
    );
}

/** The recalled message, or null when none is being recalled in this task. */
export function recalledText(recall: Recall | null, taskId: string): string | null {
    return recall?.taskId === taskId ? (recall.messages[recall.at] ?? null) : null;
}

/**
 * What a key does in the message box of a task holding `text`: the recall that follows, with null
 * for stepping past the newest message, or undefined when the key keeps its usual meaning.
 * `messages` is only asked for when stepping begins.
 */
export function stepRecall(press: Press, text: string, taskId: string, recall: Recall | null, messages: () => string[]): Recall | null | undefined {
    if (press.shiftKey || press.metaKey || press.ctrlKey || press.altKey || press.isComposing) return undefined;
    if (press.key !== 'ArrowUp' && press.key !== 'ArrowDown') return undefined;
    const up = press.key === 'ArrowUp';
    if (recall && text !== '' && recalledText(recall, taskId) === text) {
        // At the oldest message ↑ stays there, rather than moving the caret.
        const at = up ? Math.max(0, recall.at - 1) : recall.at + 1;
        return at < recall.messages.length ? { ...recall, at } : null;
    }
    if (text !== '' || !up) return undefined;
    const sent = messages();
    return sent.length ? { taskId, messages: sent, at: sent.length - 1 } : undefined;
}
