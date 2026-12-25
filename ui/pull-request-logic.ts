// What a task's pull request looks like on screen, from what GitHub said of it last. No DOM here.

import type { AgentView } from './rust/AgentView.ts';
import type { CheckOutcome } from './rust/CheckOutcome.ts';
import type { PullRequestCheck } from './rust/PullRequestCheck.ts';
import type { PullRequestStatus } from './rust/PullRequestStatus.ts';
import type { ReviewDecision } from './rust/ReviewDecision.ts';

/** The parts of a task its pull request shows by. */
type Task = Pick<AgentView, 'pull_request' | 'pull_request_watch'>;

/** How good or bad something is, for its colour. */
export type Tone = 'good' | 'bad' | 'warning' | 'muted';

/** What Rust calls each thing the agent can be asked to fix. */
export type Problem = 'conflicts' | 'checks';

/** A button that has the agent fix its pull request; `waits` says why it can't be clicked now. */
export type Fix = { problem: Problem; label: string; waits: string };

/** What GitHub said last of the task's own pull request, or null while nothing is known. */
export function statusOf(task: Task): PullRequestStatus | null {
    const status = task.pull_request_watch.status;
    return status && status.url === task.pull_request ? status : null;
}

const isOpen = (task: Task) => task.pull_request_watch.state === 'OPEN';

/** The pull request's number and state, such as “#7 · Draft”. */
export function label(task: Task): string {
    const number = (task.pull_request ?? '').match(/\/pull\/(\d+)/)?.[1];
    const states: Record<string, string> = { OPEN: statusOf(task)?.draft ? 'Draft' : 'Open', MERGED: 'Merged', CLOSED: 'Closed' };
    return [number ? `#${number}` : '', states[task.pull_request_watch.state] ?? ''].filter(Boolean).join(' · ') || 'Open';
}

const count = (checks: PullRequestCheck[], outcome: CheckOutcome) => checks.filter((check) => check.outcome === outcome).length;

/** How its checks stand: how many of each, and in words such as “1 failed · 2 running · 5 passed”. Null when it has none. */
export function checksSummary(status: PullRequestStatus): { groups: { outcome: CheckOutcome; checks: number }[]; text: string; tone: Tone } | null {
    const { checks } = status;
    if (!checks.length) return null;
    const outcomes: CheckOutcome[] = ['failed', 'cancelled', 'running', 'passed'];
    const groups = outcomes.map((outcome) => ({ outcome, checks: count(checks, outcome) })).filter((group) => group.checks > 0);
    const text = groups.map((group) => `${group.checks} ${group.outcome}`).join(' · ');
    return { groups, text, tone: count(checks, 'failed') ? 'bad' : count(checks, 'passed') === checks.length ? 'good' : 'muted' };
}

/** Whether it conflicts with its base branch. Null while GitHub doesn't know, or it isn't open. */
export function conflictLine(task: Task): { text: string; tone: Tone } | null {
    const status = statusOf(task);
    if (!status || !isOpen(task) || status.conflicts === null) return null;
    const base = status.base || 'its base branch';
    return status.conflicts ? { text: `Conflicts with ${base}`, tone: 'bad' } : { text: `No conflicts with ${base}`, tone: 'good' };
}

/** What reviewers decided, or null when the repository asks for no review. */
export function reviewLine(task: Task): { text: string; tone: Tone } | null {
    const lines: Record<ReviewDecision, { text: string; tone: Tone }> = {
        approved: { text: 'Approved', tone: 'good' },
        changes_requested: { text: 'Changes requested', tone: 'warning' },
        review_required: { text: 'Review needed', tone: 'muted' },
    };
    const review = isOpen(task) ? statusOf(task)?.review : null;
    return review ? lines[review] : null;
}

/** Whether the agent has yet to hear of a failed check. Rust notes the ones it told by this key (`check_key`). */
function untold(task: Task, status: PullRequestStatus, check: PullRequestCheck): boolean {
    const key = `check:${status.head}:${check.name}`;
    const { seen, missed } = task.pull_request_watch;
    return !seen.includes(key) || missed.includes(key);
}

/** What the agent can be asked to fix. `free` says that it isn't working and no git step runs. */
export function fixes(task: Task, free: boolean): Fix[] {
    const status = statusOf(task);
    if (!status || !isOpen(task)) return [];
    const waits = !free ? 'Once the agent finishes' : task.pull_request_watch.fix_sent ? 'The agent was asked. Refresh to ask again.' : '';
    const found: Fix[] = [];
    if (status.conflicts) found.push({ problem: 'conflicts', label: 'Fix conflicts', waits });
    if (status.checks.some((check) => check.outcome === 'failed' && untold(task, status, check))) found.push({ problem: 'checks', label: 'Fix checks', waits });
    return found;
}

/** The moment `iso` as a clock time, with its day unless that's today: it stays true while it's on screen. */
export function clockTime(iso: string, now = new Date()): string {
    const date = new Date(iso);
    const time = date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    return date.toDateString() === now.toDateString() ? time : `${date.toLocaleDateString([], { day: 'numeric', month: 'short' })}, ${time}`;
}

/** When GitHub was asked last, and whether what shows is old because it couldn't be asked since. */
export function checkedLine(task: Task, now = new Date()): { text: string; old: boolean; title: string } {
    const status = statusOf(task);
    const { error } = task.pull_request_watch;
    const at = status ? clockTime(status.read_at, now) : '';
    if (error !== null) return { text: status ? `Old: from ${at}` : 'Couldn’t check it', old: true, title: `Vixen couldn’t check it again. ${error}`.trim() };
    return { text: status ? `Checked at ${at}` : 'Not checked yet', old: false, title: 'Check again' };
}

/** The sign on a task in the sidebar: the one thing about its open pull request that matters most. Null when there's nothing to say. */
export function sign(task: Task): { tone: Tone; title: string } | null {
    const status = statusOf(task);
    if (!status || !isOpen(task)) return null;
    const old = task.pull_request_watch.error !== null ? ' (old)' : '';
    const checks = checksSummary(status);
    const conflict = conflictLine(task);
    const review = reviewLine(task);
    const said = [conflict?.tone === 'bad' ? conflict.text : '', checks ? `Checks: ${checks.text}` : '', review?.text ?? ''].filter(Boolean);
    const title = [`Pull request ${label(task)}${old}`, ...said].join('\n');
    if (conflict?.tone === 'bad' || checks?.tone === 'bad') return { tone: 'bad', title };
    if (review?.tone === 'warning') return { tone: 'warning', title };
    // Green only once nothing is left to wait for.
    const ready = !status.draft && status.conflicts === false && (!checks || checks.tone === 'good') && status.review !== 'review_required';
    return { tone: ready ? 'good' : 'muted', title };
}

/** Whether something of its pull request that shows changed. */
export function changed(before: Task | undefined, after: Task): boolean {
    const shown = (task: Task | undefined) => JSON.stringify([task?.pull_request, task?.pull_request_watch]);
    return shown(before) !== shown(after);
}
