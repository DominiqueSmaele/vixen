import { expect, test } from 'vitest';
import * as Logic from '../pull-request-logic.ts';
import type { CheckOutcome } from '../rust/CheckOutcome.ts';
import { withPullRequest } from './fixtures.ts';

const check = (name: string, outcome: CheckOutcome) => ({ name, outcome, url: null });

test('a pull request shows its number and its state', () => {
    expect(Logic.label(withPullRequest())).toBe('#7 · Open');
    expect(Logic.label(withPullRequest({}, { draft: true }))).toBe('#7 · Draft');
    expect(Logic.label(withPullRequest({}, { draft: true }, { state: 'MERGED' }))).toBe('#7 · Merged');
    expect(Logic.label(withPullRequest({}, {}, { state: 'CLOSED' }))).toBe('#7 · Closed');
    expect(Logic.label(withPullRequest({}, {}, { state: '', status: null })), 'before Vixen looked').toBe('#7');
});

test('a status of another pull request is never shown', () => {
    const moved = withPullRequest({ pull_request: 'https://github.com/acme/shop/pull/8' }, { conflicts: true });
    expect(Logic.statusOf(moved)).toBe(null);
    expect(Logic.conflictLine(moved)).toBe(null);
    expect(Logic.fixes(moved, true)).toEqual([]);
    expect(Logic.sign(moved)).toBe(null);
});

test('checks are counted by how they stand', () => {
    const summary = (...outcomes: CheckOutcome[]) => Logic.checksSummary(Logic.statusOf(withPullRequest({}, { checks: outcomes.map((outcome) => check('a', outcome)) }))!);
    expect(summary()).toBe(null);
    expect(summary('passed', 'passed')).toEqual({ groups: [{ outcome: 'passed', checks: 2 }], text: '2 passed', tone: 'good' });
    expect(summary('passed', 'running', 'failed', 'cancelled')).toMatchObject({ text: '1 failed · 1 cancelled · 1 running · 1 passed', tone: 'bad' });
    expect(summary('passed', 'cancelled')?.tone, 'cancelled is not passed').toBe('muted');
});

test('conflicts GitHub is still working out are not shown as none', () => {
    expect(Logic.conflictLine(withPullRequest({}, { conflicts: null }))).toBe(null);
    expect(Logic.conflictLine(withPullRequest({}, { conflicts: false }))?.text).toBe('No conflicts with main');
    expect(Logic.conflictLine(withPullRequest({}, { conflicts: true }))?.text).toBe('Conflicts with main');
    expect(Logic.conflictLine(withPullRequest({}, { conflicts: true }, { state: 'MERGED' })), 'nothing left to merge').toBe(null);
});

test('the review decision shows only when there is one', () => {
    expect(Logic.reviewLine(withPullRequest())).toBe(null);
    expect(Logic.reviewLine(withPullRequest({}, { review: 'approved' }))?.text).toBe('Approved');
    expect(Logic.reviewLine(withPullRequest({}, { review: 'changes_requested' }))?.text).toBe('Changes requested');
    expect(Logic.reviewLine(withPullRequest({}, { review: 'review_required' }))?.text).toBe('Review needed');
});

test('fixes are offered for conflicts and failed checks, while the task is free and was not asked', () => {
    const broken = { conflicts: true, checks: [check('tests', 'failed')] };
    const offered = (task: Parameters<typeof Logic.fixes>[0], free = true) => Logic.fixes(task, free).map((fix) => `${fix.label}${fix.waits ? ' (waits)' : ''}`);
    expect(offered(withPullRequest({}, broken))).toEqual(['Fix conflicts', 'Fix checks']);
    expect(offered(withPullRequest({}, broken), false)).toEqual(['Fix conflicts (waits)', 'Fix checks (waits)']);
    expect(offered(withPullRequest({}, broken, { fix_sent: true }))).toEqual(['Fix conflicts (waits)', 'Fix checks (waits)']);
    expect(offered(withPullRequest({}, broken, { state: 'CLOSED' }))).toEqual([]);
    expect(offered(withPullRequest({}, { checks: [check('tests', 'cancelled'), check('lint', 'running')] }))).toEqual([]);
});

test('checks the agent was told about are not offered again, unless it never heard', () => {
    const status = { checks: [check('tests', 'failed')] };
    const key = 'check:abc:tests';
    expect(Logic.fixes(withPullRequest({}, status, { seen: [key] }), true)).toEqual([]);
    expect(Logic.fixes(withPullRequest({}, status, { seen: [key], missed: [key] }), true)).toHaveLength(1);
    expect(Logic.fixes(withPullRequest({}, { ...status, head: 'def' }, { seen: [key] }), true), 'another commit').toHaveLength(1);
});

test('a status says when it was read, and that it is old once a look failed', () => {
    const now = new Date(2026, 11, 25, 15, 0);
    const today = { read_at: new Date(2026, 11, 25, 14, 3).toISOString() };
    const at = Logic.clockTime(today.read_at, now);
    expect(Logic.checkedLine(withPullRequest({}, today), now)).toMatchObject({ text: `Checked at ${at}`, old: false });
    expect(Logic.checkedLine(withPullRequest({}, today, { error: 'offline' }), now)).toEqual({
        text: `Old: from ${at}`,
        old: true,
        title: 'Vixen couldn’t check it again. offline',
    });
    expect(Logic.checkedLine(withPullRequest({}, {}, { status: null }), now).text).toBe('Not checked yet');
    expect(Logic.checkedLine(withPullRequest({}, {}, { status: null, error: '' }), now)).toMatchObject({ text: 'Couldn’t check it', old: true });
    expect(Logic.clockTime(new Date(2026, 11, 24, 14, 3).toISOString(), now), 'another day says which').toContain('24');
});

test('the sign in the sidebar shows the worst, and is green only when nothing is left to wait for', () => {
    const tone = (...from: Parameters<typeof withPullRequest>) => Logic.sign(withPullRequest(...from))?.tone;
    expect(tone({}, { conflicts: true, review: 'approved' })).toBe('bad');
    expect(tone({}, { checks: [check('tests', 'failed')] })).toBe('bad');
    expect(tone({}, { conflicts: false, review: 'changes_requested' })).toBe('warning');
    expect(tone({}, { conflicts: false, checks: [check('tests', 'passed')], review: 'approved' })).toBe('good');
    expect(tone({}, { conflicts: null }), 'GitHub isn’t sure yet').toBe('muted');
    expect(tone({}, { conflicts: false, draft: true })).toBe('muted');
    expect(tone({}, { conflicts: false, checks: [check('tests', 'running')] })).toBe('muted');
    expect(tone({}, { conflicts: true }, { state: 'MERGED' })).toBe(undefined);
    expect(Logic.sign(withPullRequest({}, { conflicts: true }, { error: 'offline' }))?.title).toContain('(old)');
});

test('only a change to the pull request draws it again', () => {
    const before = withPullRequest({}, { read_at: '2026-12-25T10:00:00Z' });
    expect(Logic.changed(before, withPullRequest({ title: 'Renamed' }, { read_at: '2026-12-25T10:00:00Z' }))).toBe(false);
    expect(Logic.changed(before, withPullRequest({}, { read_at: '2026-12-25T10:00:00Z', conflicts: true }))).toBe(true);
    expect(Logic.changed(undefined, before)).toBe(true);
});
