// The archive list's logic: which archived tasks a search finds, where in their conversation,
// and what can be done with them. No DOM here.

import type { AgentView } from './rust/AgentView.ts';
import type { ArchivedTask } from './rust/ArchivedTask.ts';
import type { Project } from './rust/Project.ts';

/** How many characters of the conversation a search hit shows on each side of the word. */
const SNIPPET_RADIUS = 40;

function wordsOf(query: string | null | undefined): string[] {
    return String(query ?? '')
        .toLowerCase()
        .split(/\s+/)
        .filter(Boolean);
}

/**
 * The archived tasks a search finds, most recently archived first: those with every word of
 * the query in their title, branch, project's name or conversation.
 */
function searchArchived(tasks: ArchivedTask[], projects: Project[], query: string | null | undefined): ArchivedTask[] {
    const words = wordsOf(query);
    const newestFirst = [...tasks].sort((a, b) => (b.archived?.at ?? '').localeCompare(a.archived?.at ?? ''));
    if (!words.length) return newestFirst;
    return newestFirst.filter((task) => {
        const project = projects.find((candidate) => candidate.id === task.project_id)?.name ?? '';
        const haystack = `${task.title} ${task.branch} ${project} ${task.text}`.toLowerCase();
        return words.every((word) => haystack.includes(word));
    });
}

/**
 * Where the conversation mentions a word of the query the title and branch don't: a short
 * piece of it around the first such word, on one line, without Markdown's marks. Null when the
 * title or branch says it all.
 */
function matchSnippet(task: ArchivedTask, query: string | null | undefined): string | null {
    const named = `${task.title} ${task.branch}`.toLowerCase();
    // Plain words: the Markdown's marks would only clutter a line this short.
    const text = task.text
        .replace(/[*`#>]+/g, '')
        .replace(/\s+/g, ' ')
        .trim();
    const lower = text.toLowerCase();
    for (const word of wordsOf(query)) {
        if (named.includes(word)) continue;
        const at = lower.indexOf(word);
        if (at < 0) continue;
        const start = Math.max(0, at - SNIPPET_RADIUS);
        const end = Math.min(text.length, at + word.length + SNIPPET_RADIUS);
        return `${start > 0 ? '…' : ''}${text.slice(start, end).trim()}${end < text.length ? '…' : ''}`;
    }
    return null;
}

/** Whether the task had a worktree, which restoring has to make again on its branch. */
function hadWorktree(task: ArchivedTask): boolean {
    return task.role !== 'reviewer' && !!task.base_commit && !task.looking;
}

/** Whether Restore can bring the task back: its branch is needed only if it had a worktree. */
function canRestore(task: ArchivedTask): boolean {
    return task.branch_exists || !hadWorktree(task);
}

/** What the archived task's page says about what's kept. */
function archivedNote(task: ArchivedTask): string {
    if (!hadWorktree(task)) return 'Its conversation is kept. Restore it to carry on.';
    if (!task.branch_exists) return task.merged ? 'Merged. Its conversation is kept.' : `Its branch ${task.branch} is gone, so it can't be restored.`;
    return `Its branch ${task.branch} and conversation are kept.`;
}

/** The archived task in the shape the conversation view draws: nothing runs. */
function asAgentView(task: ArchivedTask): AgentView {
    const { text: _text, branch_exists: _branchExists, with_its_task: _withItsTask, ...agent } = task;
    return {
        ...agent,
        pending_permissions: 0,
        running: false,
        summarizing: false,
        dev_server: false,
        app_url: null,
        app_needs_restart: false,
        waits_to_continue: false,
        runtime: null,
    };
}

/** The list without the task of this id, for when it's restored or deleted. */
function without(tasks: ArchivedTask[], id: string): ArchivedTask[] {
    return tasks.filter((task) => task.id !== id);
}

/**
 * The list once `task` was archived. A worker or reviewer that comes back with its task isn't
 * listed, and no longer is if it was; one whose task is still open is, to be restored by itself.
 */
function withArchived(tasks: ArchivedTask[], task: ArchivedTask): ArchivedTask[] {
    const others = without(tasks, task.id);
    return task.with_its_task ? others : [...others, task];
}

/** Whether `task`, as it was listed when its restore began, was archived again since. */
function archivedAgain(tasks: ArchivedTask[], task: ArchivedTask): boolean {
    const listed = tasks.find((candidate) => candidate.id === task.id);
    return !!listed && listed !== task;
}

/**
 * The tasks archived more than `days` days before `now` (milliseconds), for the clean-up. One
 * archived before it was made was dated by a wrong clock, so Vixen keeps it.
 */
function archivedBefore(tasks: ArchivedTask[], days: number, now: number): ArchivedTask[] {
    const before = now - days * 86_400_000;
    return tasks.filter((task) => {
        const at = Date.parse(task.archived?.at ?? '');
        return at < before && at >= Date.parse(task.created_at);
    });
}

export const Archive = { archivedAgain, archivedBefore, archivedNote, asAgentView, canRestore, matchSnippet, searchArchived, withArchived, without };
