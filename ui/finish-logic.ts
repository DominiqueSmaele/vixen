// Where a task's branch stands and the one next step to finish it, for the bar above the task.
// No DOM here. What always holds:
// - "Ready to merge" needs a recent answer from GitHub about exactly the commit the worktree is at,
//   with nothing left to commit or push, every check passed and no conflicts. Anything else unknown
//   says so. Rust checks it all again before it merges.
// - Of several things at once, the first in `stateOf` shows: what the user has to act on first.

import * as Agents from './agents-logic.ts';
import { checksSummary, clockTime, fixes, type Problem, statusOf } from './pull-request-logic.ts';
import type { AgentView } from './rust/AgentView.ts';
import type { BranchState } from './rust/BranchState.ts';
import type { PullRequestStatus } from './rust/PullRequestStatus.ts';

/** How long what GitHub said counts as how it is now. Vixen asks every 30 seconds while the task is open. */
export const FRESH_MS = 5 * 60_000;

export type Tint = 'neutral' | 'amber' | 'red' | 'green' | 'purple';

export type State =
    | 'busy'
    | 'not-started'
    | 'review'
    | 'merged'
    | 'closed'
    | 'needs-you'
    | 'working'
    | 'waiting'
    | 'conflicts'
    | 'unreadable'
    | 'checking'
    | 'local-changes'
    | 'behind'
    | 'checks-failed'
    | 'checks-stopped'
    | 'changes-requested'
    | 'draft'
    | 'queued'
    | 'offline'
    | 'checks-running'
    | 'review-needed'
    | 'ready'
    | 'empty'
    | 'into-parent'
    | 'committed'
    | 'uncommitted'
    | 'no-pull-request';

/** Everything the bar goes by. */
export type Situation = {
    task: AgentView;
    /** Null until it's read, and once it's too old to go by. */
    branch: BranchState | null;
    /** The branch couldn't be read the last time. */
    unreadable: boolean;
    /** What Vixen does with it now because the user asked, such as “Pushing…”; empty when nothing. */
    busy: string;
    /** No project's repository is Vixen's own: its work goes nowhere. */
    scratch: boolean;
    /** Where merging here would put the work: null when that isn't offered. */
    into: Agents.MergeWording | null;
    /** The lead or author it works for is gone. */
    orphan: boolean;
    now: Date;
};

/** What the button does. `fix-…` and `refresh` are the pull request's own, the rest `handleAction`'s. */
export type Action = 'merge-pull-request' | 'fix-conflicts' | 'fix-checks' | 'refresh' | 'open' | 'pull-request' | 'commit' | 'merge' | 'send-review' | 'ask-update';

export type Bar = {
    state: State;
    tint: Tint;
    /** Such as “#42”; empty without a pull request. */
    chip: string;
    title: string;
    line: string;
    spinner: boolean;
    /** The one next step; `waits` says why it can't be clicked now. */
    button: { label: string; action: Action; waits: string } | null;
};

const failed = (status: PullRequestStatus) => status.checks.some((check) => check.outcome === 'failed');
const some = (count: number, thing: string) => `${count} ${thing}${count === 1 ? '' : 's'}`;

/** Whether GitHub's answer may be too old to go by. */
const old = (task: AgentView, status: PullRequestStatus, now: Date) => task.pull_request_watch.error !== null || now.getTime() - Date.parse(status.read_at) > FRESH_MS;

/** The one thing about the task's branch that shows: what comes first here is what the user acts on first. */
export function stateOf({ task, branch, unreadable, busy, scratch, into, now }: Situation): State {
    const watch = task.pull_request_watch;
    if (busy || branch?.busy) return 'busy';
    if (!task.base_commit) return 'not-started';
    if (task.status === 'needs_you') return 'needs-you';
    if (!Agents.canFinish(task)) return 'working';
    if (task.role === 'reviewer') return 'review';
    if (task.merged || watch.state === 'MERGED') return 'merged';
    if (task.pull_request && watch.state === 'CLOSED') return 'closed';
    if (task.limit_wait) return 'waiting';
    return task.pull_request ? onGitHub(task, branch, unreadable, now) : here(task, branch, unreadable, scratch, into);
}

/** For a task with an open pull request. */
function onGitHub(task: AgentView, branch: BranchState | null, unreadable: boolean, now: Date): State {
    const status = statusOf(task);
    if (!branch) return unreadable ? 'unreadable' : 'checking';
    // Before what GitHub says of the commits it has: these may be what resolves a conflict or a check.
    if (branch.to_commit > 0 || (branch.to_push ?? 0) > 0) return 'local-changes';
    if (status?.conflicts) return 'conflicts';
    if (!status) return task.pull_request_watch.error === null ? 'checking' : 'offline';
    if (status.head !== branch.head) return 'behind';
    if (failed(status)) return 'checks-failed';
    if (status.checks.some((check) => check.outcome === 'cancelled')) return 'checks-stopped';
    if (status.review === 'changes_requested') return 'changes-requested';
    if (status.draft) return 'draft';
    if (task.pull_request_watch.merge_sent) return 'queued';
    // From here on it says that something runs, waits or is done, which only holds just after a look.
    if (task.pull_request_watch.error !== null) return 'offline';
    if (old(task, status, now)) return 'checking';
    if (status.checks.some((check) => check.outcome !== 'passed')) return 'checks-running';
    if (status.review === 'review_required') return 'review-needed';
    if (!status.settled || status.conflicts !== false) return 'checking';
    return 'ready';
}

/** For a task without a pull request. */
function here(task: AgentView, branch: BranchState | null, unreadable: boolean, scratch: boolean, into: Agents.MergeWording | null): State {
    if (!branch) return unreadable ? 'unreadable' : 'checking';
    if (!branch.to_commit && !branch.ahead) return 'empty';
    if (task.role === 'worker') return 'into-parent';
    if (branch.pull_requests && !scratch) return 'no-pull-request';
    // It can only be merged here, which its conflicts stand in the way of.
    if (into && task.base_conflicts?.length) return 'conflicts';
    if (branch.to_commit) return 'uncommitted';
    return 'committed';
}

/** States merging when ready takes care of by itself: there's nothing for the user to do. */
const BY_ITSELF: State[] = [
    'checking',
    'local-changes',
    'offline',
    'queued',
    'checks-running',
    'review-needed',
    'ready',
    'not-started',
    'committed',
    'uncommitted',
    'no-pull-request',
];

/** The bar for a task, or null while it only looks around and has no branch to finish. */
export function barFor(situation: Situation): Bar | null {
    const { task } = situation;
    if (task.looking) return null;
    const state = stateOf(situation);
    const number = (task.pull_request ?? '').match(/\/pull\/(\d+)/)?.[1];
    const bar: Bar = { state, chip: number ? `#${number}` : task.pull_request ? 'PR' : '', tint: 'neutral', line: '', spinner: false, button: null, ...lookOf(state, situation) };
    const own = Agents.mergeWhenReadyLabel(task);
    if (!own || !BY_ITSELF.includes(state)) return bar;
    // What it waits for stays visible; the menu switches it off.
    return { ...bar, tint: 'neutral', title: own, line: state === 'ready' ? 'Vixen merges it in a moment' : bar.title, button: null };
}

type Look = Partial<Omit<Bar, 'state' | 'chip'>> & { title: string };

function lookOf(state: State, { task, branch, busy, into, orphan, now }: Situation): Look {
    const status = statusOf(task);
    const base = status?.base || task.base_branch;
    const button = (label: string, action: Action, waits = '') => ({ label, action, waits });
    const onGitHubToo = button('Open on GitHub', 'open');
    const target = `Target ${base}`;
    const at = status ? `As of ${clockTime(status.read_at, now)}` : '';
    const stale = status && old(task, status, now) ? ` · ${at}` : '';
    switch (state) {
        case 'busy':
            return { title: busy || 'Vixen is working on the branch…', line: target, spinner: true };
        case 'not-started':
            return { title: 'No branch yet', line: target };
        case 'needs-you':
            return { title: 'The agent waits for you', line: 'Answer it first' };
        case 'working':
            return { title: task.role === 'reviewer' ? 'Reviewing' : 'The agent is working', line: task.role === 'reviewer' ? '' : target };
        case 'review':
            return { title: 'Review finished', line: 'The agent can work on it', button: button('Send to agent', 'send-review', orphan ? 'The task it reviewed is gone' : '') };
        case 'merged':
            return { title: 'Merged', line: `${shortBranch(task.branch)} into ${base}`, tint: 'purple' };
        case 'closed':
            return { title: 'Closed', line: 'Closed without being merged', tint: 'red', button: onGitHubToo };
        case 'waiting':
            return { title: 'Waiting for the usage limit', line: 'The agent isn’t done yet' };
        case 'conflicts':
            return task.pull_request
                ? { title: 'Conflicts', line: `With ${base}${stale}`, tint: 'red', button: fixButton(task, 'conflicts', 'Fix conflicts', 'fix-conflicts') }
                : { title: 'Conflicts', line: `With ${base}: ${Agents.fileList(task.base_conflicts ?? [], 2)}`, tint: 'red', button: button('Ask agent to update', 'ask-update') };
        case 'unreadable':
            return { title: 'Couldn’t read the branch', line: 'Vixen tries again in a moment' };
        case 'checking':
            return { title: 'Checking…', line: target };
        case 'offline':
            return { title: 'Couldn’t check GitHub', line: at || 'Its state isn’t known', tint: 'amber', button: button('Check again', 'refresh') };
        case 'local-changes':
            return {
                title: 'Local changes',
                line: countsLine(branch, 'push'),
                tint: 'amber',
                button: branch?.to_commit ? button('Commit and push', 'pull-request') : button('Push', 'pull-request'),
            };
        case 'behind':
            return { title: 'Other commits on GitHub', line: 'This task doesn’t have them', tint: 'amber', button: onGitHubToo };
        case 'checks-failed':
            return { title: 'Checks failed', line: `${checksLine(status)}${stale}`, tint: 'red', button: fixButton(task, 'checks', 'Fix checks', 'fix-checks') };
        case 'checks-stopped':
            return { title: 'Checks were cancelled', line: `${checksLine(status)}${stale}`, tint: 'amber', button: onGitHubToo };
        case 'changes-requested':
            return { title: 'Changes requested', line: `By a reviewer${stale}`, tint: 'amber', button: onGitHubToo };
        case 'draft':
            return { title: 'Draft', line: `Not up for merging yet${stale}`, button: onGitHubToo };
        case 'queued':
            return { title: 'Merging on GitHub', line: 'Once it’s its turn', button: button('Check again', 'refresh') };
        case 'checks-running':
            return { title: 'Checks running', line: checksLine(status), tint: 'amber' };
        case 'review-needed':
            return { title: 'Review needed', line: checksLine(status), tint: 'amber', button: onGitHubToo };
        case 'ready':
            return { title: 'Ready to merge', line: checksLine(status), tint: 'green', button: button('Merge', 'merge-pull-request') };
        case 'empty':
            return { title: 'No changes yet', line: target };
        case 'into-parent':
            return { title: 'Not merged yet', line: countsLine(branch, 'merge'), button: button('Commit & merge', 'merge', orphan ? 'Its lead is gone' : '') };
        case 'no-pull-request':
            return { title: 'No pull request yet', line: target, button: button('Create pull request', 'pull-request') };
        case 'uncommitted':
            return {
                title: 'Local changes',
                line: into ? countsLine(branch, 'merge') : some(branch?.to_commit ?? 0, 'file') + ' to commit',
                tint: 'amber',
                button: button('Commit', 'commit'),
            };
        case 'committed':
            return into
                ? { title: 'Not merged yet', line: `${countsLine(branch, 'merge')} into ${base}`, button: button('Merge', 'merge') }
                : { title: 'Committed', line: some(branch?.ahead ?? 0, 'commit') };
    }
}

function fixButton(task: AgentView, problem: Problem, label: string, action: Action): Bar['button'] {
    const fix = fixes(task, true).find((candidate) => candidate.problem === problem);
    return { label, action, waits: fix ? fix.waits : 'The agent was told already' };
}

/** Such as “2 files to commit, 1 commit to push”. */
function countsLine(branch: BranchState | null, goes: 'push' | 'merge'): string {
    const commits = goes === 'push' ? (branch?.to_push ?? 0) : (branch?.ahead ?? 0);
    const files = branch?.to_commit ?? 0;
    return [files ? `${some(files, 'file')} to commit` : '', commits ? `${some(commits, 'commit')} to ${goes}` : ''].filter(Boolean).join(', ');
}

/** Such as “7 checks passed”, or how many stand each way. */
function checksLine(status: PullRequestStatus | null): string {
    const summary = status && checksSummary(status);
    if (!summary) return 'No checks';
    return summary.tone === 'good' ? `${some(summary.groups[0]?.checks ?? 0, 'check')} passed` : summary.text;
}

/** A branch without its prefix: “answer-to-everything” for “vixen/answer-to-everything”. */
export function shortBranch(branch: string): string {
    return branch.slice(branch.lastIndexOf('/') + 1);
}

/** Whether the agent can be asked to get the task's work merged on GitHub. */
export function canAskToMerge({ task, branch, scratch }: Pick<Situation, 'task' | 'branch' | 'scratch'>): boolean {
    if (scratch || (task.role !== 'solo' && task.role !== 'lead') || task.merged) return false;
    return task.pull_request ? !['MERGED', 'CLOSED'].includes(task.pull_request_watch.state) : !!branch?.pull_requests;
}

/** The branch a task's work is merged into: its pull request's, once it has one. */
export function mergesInto(task: AgentView): string {
    return statusOf(task)?.base || task.base_branch;
}

/** What the agent is asked for “Ask Agent to Merge…”, for the user to change before it's sent. */
export function askToMergeText(task: AgentView, branch: BranchState | null): string {
    const status = statusOf(task);
    const base = mergesInto(task);
    const lines = [
        task.pull_request ? `Get your pull request ${task.pull_request} merged into ${base}.` : `Open a pull request for your branch into ${base}, and get it merged.`,
        'Commit and push your work first, without forcing it.',
    ];
    if (status?.conflicts) lines.push(`It conflicts with ${base}: merge the latest ${base} into your branch, don't rebase, and keep what both sides meant.`);
    const failing = (status?.checks ?? []).filter((check) => check.outcome === 'failed').map((check) => check.name);
    if (failing.length) lines.push(`These checks failed: ${failing.join(', ')}. Find out why and fix them.`);
    if (status?.review === 'changes_requested') lines.push('A reviewer asked for changes: make them.');
    const method = branch?.merge_method;
    const how = method && method !== 'automatic' ? `with \`gh pr merge --${method}\`` : 'with `gh pr merge`, in a way the repository allows';
    lines.push(`Once every check passed and nobody still has to review it, merge it ${how} and \`--match-head-commit\` for the commit you checked.`);
    lines.push('Stop and ask me when something needs a decision.');
    return lines.join(' ');
}
