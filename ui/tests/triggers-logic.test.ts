import { expect, test } from 'vitest';
import type { TriggerInput } from '../rust/TriggerInput.ts';
import type { TriggerView } from '../rust/TriggerView.ts';
import { WHENS, describeTrigger, draftTrigger, fieldsOf, switchKind, triggerProblem, triggerSummary } from '../triggers-logic.ts';

const now = new Date(2026, 11, 25, 12, 0);

function trigger(fields: Partial<TriggerView> = {}): TriggerView {
    return { ...draftTrigger('shop'), id: 't1', name: 'Fix bugs', label: 'agent', last_run: null, last_error: null, waiting: 0, left_alone: 0, ...fields };
}

test('a trigger says what it waits for, for each kind', () => {
    expect(WHENS.map(({ value }) => describeTrigger({ when: value, label: 'agent', sentry_project: 'acme/shop', severity: 'medium', webhook_path: '' }))).toEqual([
        'GitHub issues labelled “agent”',
        'GitHub reviews asked of you',
        'Linear issues labelled “agent”',
        'New Sentry errors in acme/shop',
        'CI failures on the base branch',
        'Dependabot alerts rated medium or worse',
        'Failed webhooks',
    ]);
    expect(describeTrigger(trigger({ when: 'failed_webhook', webhook_path: '/webhooks/stripe' }))).toBe('Failed webhooks to /webhooks/stripe');
    expect(describeTrigger(trigger({ when: 'dependabot_alert', severity: 'critical' }))).toBe('Critical Dependabot alerts');
});

test('the line under a trigger says how it is going', () => {
    const summary = (fields: Partial<TriggerView>, project: string | null = 'shop') =>
        triggerSummary(trigger(fields), project, now).replace('GitHub issues labelled “agent” · ', '');
    expect(summary({})).toBe('shop · nothing started yet');
    expect(summary({ last_run: new Date(2026, 11, 25, 9, 5).toISOString() })).toBe('shop · last started today at 09:05');
    expect(summary({ waiting: 1, left_alone: 2 })).toBe('shop · 1 waits until tomorrow · 2 from outside the project left alone · nothing started yet');
    expect(summary({ last_error: 'No network.', waiting: 3 })).toBe('shop · failed: No network.');
    expect(summary({ on: false, last_error: 'No network.' }, null)).toBe('project removed · off');
});

test('another kind brings its own prompt, but keeps one the user wrote', () => {
    const draft = draftTrigger('shop');
    const review = switchKind('github_review', draft.prompt);
    expect(review.prompt).toContain('Review this pull request');
    expect(review.planFirst, 'a review has nothing to plan').toBe(false);
    expect(switchKind('sentry_error', review.prompt)).toEqual({ prompt: 'Find the cause of this error and fix it.', planFirst: true });
    expect(switchKind('sentry_error', 'My own words').prompt).toBe('My own words');
    expect(fieldsOf('linear_issue')).toEqual({ label: true, sentry: false, severity: false, path: false, outsiders: false });
});

test('a trigger that can’t work is refused before it’s saved, only for what its kind uses', () => {
    const problem = (fields: Partial<TriggerInput>) => triggerProblem({ ...draftTrigger('shop'), name: 'Fix bugs', label: 'agent', ...fields }, ['shop']);
    expect(problem({})).toBeNull();
    expect(problem({ name: ' ' })).toContain('name');
    expect(problem({ project_id: 'gone' })).toContain('project');
    expect(problem({ project_id: 'gone', on: false })).toBeNull();
    expect(problem({ label: 'a, b' })).toContain('label');
    expect(problem({ label: '', when: 'github_review' })).toBeNull();
    expect(problem({ when: 'sentry_error', sentry_project: 'shop' })).toContain('organization/project');
    expect(problem({ when: 'sentry_error', sentry_project: 'acme/shop', label: '' })).toBeNull();
    expect(problem({ when: 'failed_webhook', label: '', webhook_path: 'x'.repeat(201) })).toContain('path');
    expect(problem({ when: 'failed_webhook', label: '' })).toBeNull();
    expect(problem({ prompt: '' })).toContain('prompt');
    for (const daily_limit of [0, 101, 1.5, Number.NaN]) expect(problem({ daily_limit })).toContain('between 1 and 100');
});
