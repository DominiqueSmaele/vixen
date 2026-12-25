// Editing one of a task's files: what counts as unsaved, what Tab does, and what a refused save
// says. No DOM, no Tauri, so it can be tested without a browser.

import type { AgentFile } from './rust/AgentFile.ts';
import type { AgentView } from './rust/AgentView.ts';
import type { FileDiff } from './rust/FileDiff.ts';
import type { FileSave } from './rust/FileSave.ts';

/** A file being edited. */
type Draft = {
    agentId: string;
    path: string;
    /** What the file held when it was opened or last saved: a save goes through only while it still does. */
    opened: string;
    /** What the user has typed, with plain newlines as a text area gives them. */
    text: string;
    /** The file as it is now, when that's no longer what was opened. */
    theirs: AgentFile | null;
};

/** A line of code on screen, and whether the task changed it. */
type SeenLine = { number: number; changed: boolean };

/** Text to put between `from` and `to`, and what is selected then. */
type Typed = { from: number; to: number; text: string; start: number; end: number };

/** `text` as a text area holds it: every line ending a plain newline. Rust puts the file's own back. */
function plain(text: string): string {
    return text.replace(/\r\n?/g, '\n');
}

function newDraft(agentId: string, path: string, opened: string): Draft {
    return { agentId, path, opened, text: plain(opened), theirs: null };
}

function isUnsaved(draft: Draft): boolean {
    return draft.text !== plain(draft.opened);
}

/** The draft once a save was answered. What was typed stays, also what was typed since. */
function afterSave(draft: Draft, { saved, file }: FileSave): Draft {
    return saved ? { ...draft, opened: file.text ?? draft.opened, theirs: null } : { ...draft, theirs: file };
}

/** The draft once the file was read again. What was typed stays. */
function afterRead(draft: Draft, file: AgentFile): Draft {
    return { ...draft, theirs: file.text === draft.opened ? null : file };
}

/** What the editor says while the file isn't what it opened, and whether there's a newer text to load. */
function changedNote(draft: Draft): { text: string; loadable: boolean } | null {
    if (!draft.theirs) return null;
    if (draft.theirs.text !== null) return { text: 'This file changed since you opened it, so Vixen won’t save over it.', loadable: true };
    return { text: `${draft.theirs.problem ?? ''} Copy your text to keep it.`.trim(), loadable: false };
}

/** Whether the task's files can be edited: it has a worktree of its own. */
function canEdit(agent: AgentView | null | undefined): boolean {
    return !!agent && !agent.archived && !!agent.base_commit && !agent.looking && agent.role !== 'reviewer' && agent.status !== 'preparing';
}

/** Whether a file among the changes can be opened to edit. */
function canEditChanged(file: FileDiff): boolean {
    return file.status !== 'deleted' && !file.binary;
}

/** The line to open the editor at: the first change on screen, or else what is, or else the file's first change. */
function startLine(seen: SeenLine[], diff: FileDiff | null): number {
    const shown = seen.find((line) => line.changed) ?? seen[0];
    if (shown) return shown.number;
    const lines = diff?.hunks.flatMap((hunk) => hunk.lines) ?? [];
    return (lines.find((line) => line.kind === 'added') ?? lines.find((line) => line.new_number))?.new_number ?? 1;
}

/** Where line `number` starts in `text`; the last line for one that's no longer there. */
function offsetOfLine(text: string, number: number): number {
    let offset = 0;
    for (let line = 1; line < number; line++) {
        const next = text.indexOf('\n', offset);
        if (next === -1) break;
        offset = next + 1;
    }
    return offset;
}

function lineCount(text: string): number {
    return text.split('\n').length;
}

/** One level of indentation, as the file has it: a tab, or its smallest step of spaces. Four spaces in a file with none. */
function indentUnit(text: string): string {
    const starts = [...text.matchAll(/^(\t+| {2,})(?=\S)/gm)].map((match) => match[1] ?? '');
    const spaces = starts.filter((start) => !start.startsWith('\t'));
    if (starts.length - spaces.length > spaces.length) return '\t';
    return ' '.repeat(spaces.length ? Math.min(8, ...spaces.map((start) => start.length)) : 4);
}

/** What Tab types with `start` to `end` selected: one level in, for every line of a selection of several. With `back`, one level out. */
function tab(text: string, start: number, end: number, back: boolean): Typed {
    const unit = indentUnit(text);
    if (!back && !text.slice(start, end).includes('\n')) return { from: start, to: end, text: unit, start: start + unit.length, end: start + unit.length };
    const from = text.lastIndexOf('\n', start - 1) + 1;
    // A selection that ends where a line starts leaves that line alone.
    const last = end > start && text[end - 1] === '\n' ? end - 1 : end;
    const next = text.indexOf('\n', last);
    const to = next === -1 ? text.length : next;
    const level = unit === '\t' ? /^(\t| {1,4})/ : new RegExp(`^(\t| {1,${unit.length}})`);
    const lines = text.slice(from, to).split('\n');
    const moved = lines.map((line) => (back ? line.replace(level, '') : line && unit + line));
    const first = (moved[0]?.length ?? 0) - (lines[0]?.length ?? 0);
    const typed = moved.join('\n');
    return { from, to, text: typed, start: Math.max(from, start + first), end: Math.max(from, end + typed.length - (to - from)) };
}

export { afterRead, afterSave, canEdit, canEditChanged, changedNote, indentUnit, isUnsaved, lineCount, newDraft, offsetOfLine, plain, startLine, tab };
export type { Draft, SeenLine };
