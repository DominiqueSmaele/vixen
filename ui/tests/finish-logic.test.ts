import { expect, test } from 'vitest';
import { mergeWording } from '../agents-logic.ts';
import * as Finish from '../finish-logic.ts';
import type { AgentView } from '../rust/AgentView.ts';
import type { CheckOutcome } from '../rust/CheckOutcome.ts';
import { agent, branch, withPullRequest } from './fixtures.ts';

const now = new Date();
const check = (name: string, outcome: CheckOutcome) => ({ name, outcome, url: null });
const passed = [check('tests', 'passed'), check('lint', 'passed')];
const green = { conflicts: false, checks: passed };
const own = (fields: Partial<AgentView> = {}) => agent({ base_commit: 'base', base_branch: 'main', branch: 'vixen/answer-to-everything', ...fields });

/** What the bar goes by for `task`, on a branch that's all pushed. */
function situation(task: AgentView, fields: Partial<Finish.Situation> = {}): Finish.Situation {
    return { task, branch: branch(), unreadable: false, busy: '', scratch: false, into: null, orphan: false, now, ...fields };
}
const bar = (task: AgentView, fields: Partial<Finish.Situation> = {}) => Finish.barFor(situation(task, fields));
const state = (task: AgentView, fields: Partial<Finish.Situation> = {}) => Finish.stateOf(situation(task, fields));

test('the bar goes from no pull request, over local changes and ready, to merged', () => {
    expect(bar(own())).toMatchObject({
        tint: 'neutral',
        chip: '',
        title: 'No pull request yet',
        line: 'Target main',
        button: { label: 'Create pull request', action: 'pull-request' },
    });
    expect(bar(withPullRequest({}, green), { branch: branch({ to_commit: 2, to_push: 1 }) })).toMatchObject({
        tint: 'amber',
        chip: '#7',
        title: 'Local changes',
        line: '2 files to commit, 1 commit to push',
        button: { label: 'Commit and push', action: 'pull-request' },
    });
    expect(bar(withPullRequest({}, green))).toMatchObject({
        tint: 'green',
        title: 'Ready to merge',
        line: '2 checks passed',
        button: { label: 'Merge', action: 'merge-pull-request', waits: '' },
    });
    const merged = withPullRequest({ branch: 'vixen/answer-to-everything' }, green, { state: 'MERGED' });
    expect(bar(merged)).toMatchObject({ tint: 'purple', chip: '#7', title: 'Merged', line: 'answer-to-everything into main', button: null });
});

test('each state of a pull request has its own bar', () => {
    const shown = (...from: Parameters<typeof withPullRequest>) => {
        const { tint, title, line, button } = bar(withPullRequest(...from))!;
        return [tint, title, line, button?.label ?? null];
    };
    expect(shown({}, { ...green, checks: [...passed, check('build', 'running')] })).toEqual(['amber', 'Checks running', '1 running · 2 passed', null]);
    expect(shown({}, { ...green, checks: [...passed, check('build', 'failed')] })).toEqual(['red', 'Checks failed', '1 failed · 2 passed', 'Fix checks']);
    expect(shown({}, { ...green, checks: [check('build', 'cancelled')] })).toEqual(['amber', 'Checks were cancelled', '1 cancelled', 'Open on GitHub']);
    expect(shown({}, { ...green, conflicts: true })).toEqual(['red', 'Conflicts', 'With main', 'Fix conflicts']);
    expect(shown({}, { ...green, review: 'changes_requested' })).toEqual(['amber', 'Changes requested', 'By a reviewer', 'Open on GitHub']);
    expect(shown({}, { ...green, review: 'review_required' })).toEqual(['amber', 'Review needed', '2 checks passed', 'Open on GitHub']);
    expect(shown({}, { ...green, draft: true })).toEqual(['neutral', 'Draft', 'Not up for merging yet', 'Open on GitHub']);
    expect(shown({}, green, { state: 'CLOSED' })).toEqual(['red', 'Closed', 'Closed without being merged', 'Open on GitHub']);
    expect(shown({}, green, { merge_sent: true })).toEqual(['neutral', 'Merging on GitHub', 'Once it’s its turn', 'Check again']);
    expect(shown({}, { ...green, checks: [] })).toEqual(['green', 'Ready to merge', 'No checks', 'Merge']);
    expect(shown({}, {}, { status: null, error: 'offline' })).toEqual(['amber', 'Couldn’t check GitHub', 'Its state isn’t known', 'Check again']);
    expect(bar(withPullRequest({}, green), { busy: 'Merging…' })).toMatchObject({ state: 'busy', title: 'Merging…', spinner: true, button: null });
    expect(bar(withPullRequest({}, green), { branch: branch({ busy: true }) }), 'also a step Vixen takes by itself').toMatchObject({ state: 'busy', button: null });
});

test('of several things at once, the one to act on first shows', () => {
    const everything = { conflicts: true, draft: true, review: 'changes_requested' as const, checks: [check('a', 'failed'), check('b', 'cancelled'), check('c', 'running')] };
    const dirty = { branch: branch({ to_commit: 1 }) };
    const working = withPullRequest({ status: 'working' }, everything);
    expect(state(working, { ...dirty, busy: 'Discarding…' })).toBe('busy');
    expect(state(working, dirty)).toBe('working');
    // Each next one has what came before it taken away.
    const limited = { limit_wait: { until: 0, whole_plan: true } } as Partial<AgentView>;
    expect(state(withPullRequest(limited, everything, { state: 'MERGED' }), dirty)).toBe('merged');
    expect(state(withPullRequest(limited, everything, { state: 'CLOSED' }), dirty)).toBe('closed');
    expect(state(withPullRequest(limited, everything), dirty)).toBe('waiting');
    expect(state(withPullRequest({}, everything), dirty), 'they may be what resolves the conflict').toBe('local-changes');
    expect(state(withPullRequest({}, everything), { branch: branch({ head: 'def' }) })).toBe('conflicts');
    expect(state(withPullRequest({}, { ...everything, conflicts: null }), { branch: branch({ head: 'def' }) })).toBe('behind');
    expect(state(withPullRequest({}, { ...everything, conflicts: null }))).toBe('checks-failed');
    const rest = everything.checks.slice(1);
    expect(state(withPullRequest({}, { ...everything, conflicts: null, checks: rest }))).toBe('checks-stopped');
    const running = everything.checks.slice(2);
    expect(state(withPullRequest({}, { ...everything, conflicts: null, checks: running }))).toBe('changes-requested');
    expect(state(withPullRequest({}, { ...everything, conflicts: null, checks: running, review: 'review_required' }))).toBe('draft');
    const waiting = { conflicts: null, checks: running, review: 'review_required' as const };
    expect(state(withPullRequest({}, waiting, { error: 'offline' }))).toBe('offline');
    expect(state(withPullRequest({}, waiting))).toBe('checks-running');
    expect(state(withPullRequest({}, { ...waiting, checks: passed }))).toBe('review-needed');
    expect(state(withPullRequest({}, { conflicts: null, checks: passed }))).toBe('checking');
    expect(state(withPullRequest({}, green))).toBe('ready');
});

test('it is never ready on old or unknown data, with work not pushed, or while checks may still start', () => {
    const ready = withPullRequest({}, green);
    expect(state(ready)).toBe('ready');
    for (const fields of [
        { branch: null },
        { branch: null, unreadable: true },
        { branch: branch({ to_commit: 1 }) },
        { branch: branch({ to_push: 1 }) },
        { branch: branch({ head: 'def' }) },
        { branch: branch({ busy: true }) },
        { busy: 'Pushing…' },
        { now: new Date(now.getTime() + Finish.FRESH_MS + 60_000) },
    ])
        expect(state(ready, fields), JSON.stringify(fields)).not.toBe('ready');
    for (const task of [
        withPullRequest({}, green, { error: 'offline' }),
        withPullRequest({}, green, { state: 'CLOSED' }),
        withPullRequest({}, green, { status: null }),
        withPullRequest({}, { ...green, conflicts: null }),
        withPullRequest({}, { ...green, settled: false, checks: [] }),
        withPullRequest({}, { ...green, checks: [check('a', 'running')] }),
        withPullRequest({ pull_request: 'https://github.com/acme/shop/pull/8' }, green),
        withPullRequest({ status: 'working' }, green),
        withPullRequest({ status: 'needs_you' }, green),
    ])
        expect(state(task)).not.toBe('ready');
});

test('only what is left to push needs no message', () => {
    expect(bar(withPullRequest({}, green), { branch: branch({ to_push: 3 }) })).toMatchObject({ line: '3 commits to push', button: { label: 'Push', action: 'pull-request' } });
});

test('a fix the agent already heard of waits, and old news says from when it is', () => {
    const failing = { ...green, checks: [check('tests', 'failed')] };
    expect(bar(withPullRequest({}, failing))?.button?.waits).toBe('');
    expect(bar(withPullRequest({}, failing, { fix_sent: true }))?.button?.waits).toContain('was asked');
    expect(bar(withPullRequest({}, failing, { seen: ['check:abc:tests'] }))?.button?.waits).toBe('The agent was told already');
    expect(bar(withPullRequest({}, failing, { error: 'offline' }))?.line).toContain('As of');
});

test('without a way to make a pull request the bar commits and merges here, and never mentions one', () => {
    const local = (fields = {}) => ({ into: mergeWording(own(), [], true, false), branch: branch({ pull_requests: false, to_push: null, ...fields }) });
    expect(bar(own(), local({ to_commit: 2, ahead: 0 }))).toMatchObject({ title: 'Local changes', line: '2 files to commit', button: { label: 'Commit', action: 'commit' } });
    expect(bar(own(), local({ ahead: 2 }))).toMatchObject({ title: 'Not merged yet', line: '2 commits to merge into main', button: { label: 'Merge', action: 'merge' } });
    expect(bar(own({ base_conflicts: ['a.txt'] }), local())).toMatchObject({ title: 'Conflicts', line: 'With main: a.txt', button: { action: 'ask-update' } });
    expect(bar(own(), local({ ahead: 0 }))).toMatchObject({ title: 'No changes yet', button: null });
    for (const branchNow of [local({ to_commit: 1 }), local(), local({ ahead: 0 })]) expect(JSON.stringify(bar(own(), branchNow))).not.toMatch(/pull request/i);
    expect(Finish.canAskToMerge({ ...situation(own()), ...local() })).toBe(false);
    // No project: its work goes nowhere.
    expect(bar(own(), { scratch: true, branch: branch() })).toMatchObject({ title: 'Committed', button: null });
    expect(bar(own(), { scratch: true, branch: branch({ to_commit: 1, ahead: 3 }) })).toMatchObject({ line: '1 file to commit', button: { action: 'commit' } });
});

test('workers, reviewers and tasks waiting on the limit each have their own bar', () => {
    const worker = own({ role: 'worker' });
    expect(bar(worker, { branch: branch({ to_commit: 1 }) })).toMatchObject({
        line: '1 file to commit, 1 commit to merge',
        button: { label: 'Commit & merge', action: 'merge', waits: '' },
    });
    expect(bar(worker, { orphan: true })?.button?.waits).toBe('Its lead is gone');
    const reviewer = own({ role: 'reviewer' });
    expect(bar(reviewer, { branch: null })).toMatchObject({ title: 'Review finished', button: { action: 'send-review', waits: '' } });
    expect(bar({ ...reviewer, status: 'working' })).toMatchObject({ title: 'Reviewing', button: null });
    expect(bar(own({ limit_wait: { until: 0, whole_plan: true } as AgentView['limit_wait'] }))).toMatchObject({ title: 'Waiting for the usage limit', button: null });
    expect(bar(own({ base_commit: '', status: 'queued' }), { branch: null })).toMatchObject({ title: 'No branch yet', button: null });
    expect(bar(own({ looking: true }))).toBeNull();
});

test('merging when ready takes the button away, but not what the user has to do', () => {
    const wish = { ...own().merge_when_ready, on: true };
    const auto = (status = {}) => bar(withPullRequest({ merge_when_ready: wish }, { ...green, ...status }));
    expect(auto()).toMatchObject({ title: 'Merges when green', button: null });
    expect(auto({ checks: [check('a', 'running')] })).toMatchObject({ title: 'Merges when green', line: 'Checks running', button: null });
    expect(auto({ conflicts: true })).toMatchObject({ title: 'Conflicts', button: { label: 'Fix conflicts' } });
    expect(auto({ checks: [check('a', 'failed')] })).toMatchObject({ title: 'Checks failed' });
    expect(bar(own({ merge_when_ready: wish }))).toMatchObject({ title: 'Merges when ready', line: 'No pull request yet', button: null });
});

test('the agent is asked to merge with what stands in the way, the project’s way', () => {
    const text = Finish.askToMergeText(
        withPullRequest({}, { conflicts: true, review: 'changes_requested', checks: [check('tests', 'failed')] }),
        branch({ merge_method: 'squash' }),
    );
    for (const said of ['/pull/7', 'conflicts with main', 'These checks failed: tests.', 'asked for changes', 'gh pr merge --squash', '--match-head-commit', 'without forcing']) {
        expect(text).toContain(said);
    }
    expect(Finish.askToMergeText(own(), branch())).toContain('Open a pull request for your branch into main');
    expect(Finish.canAskToMerge(situation(own()))).toBe(true);
    expect(Finish.canAskToMerge(situation(own({ role: 'worker' })))).toBe(false);
    expect(Finish.canAskToMerge(situation(withPullRequest({}, green, { state: 'MERGED' })))).toBe(false);
});
