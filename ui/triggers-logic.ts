/**
 * Triggers as the Settings page says them: what starts each, for which project, and how it's going.
 */

import type { Severity } from './rust/Severity.ts';
import type { TriggerInput } from './rust/TriggerInput.ts';
import type { TriggerView } from './rust/TriggerView.ts';
import type { When } from './rust/When.ts';
import { whenText } from './schedules-logic.ts';

export const WHENS: { value: When; label: string }[] = [
    { value: 'github_issue', label: 'A GitHub issue has a label' },
    { value: 'github_review', label: 'GitHub asks you for a review' },
    { value: 'linear_issue', label: 'A Linear issue has a label' },
    { value: 'sentry_error', label: 'Sentry sees a new error' },
    { value: 'failed_ci', label: 'CI fails on the base branch' },
    { value: 'dependabot_alert', label: 'Dependabot opens an alert' },
    { value: 'failed_webhook', label: 'Your app fails on a webhook' },
];

/** How bad a Dependabot alert has to be, mildest first. */
export const SEVERITIES: { value: Severity; label: string }[] = [
    { value: 'low', label: 'Low' },
    { value: 'medium', label: 'Medium' },
    { value: 'high', label: 'High' },
    { value: 'critical', label: 'Critical' },
];

/** What each kind's tasks are told, unless the user writes something else. */
const PROMPTS: Record<When, string> = {
    github_issue: 'Fix this issue.',
    github_review: 'Review this pull request. Say what must change before it’s merged, and why.',
    linear_issue: 'Do what this issue asks.',
    sentry_error: 'Find the cause of this error and fix it.',
    failed_ci: 'Find out why this workflow fails and fix it.',
    dependabot_alert: 'Upgrade this package to a fixed version, and check that the app still works.',
    failed_webhook: 'Find out why the app fails on this webhook and fix it.',
};

/** The most tasks a day a trigger can be set to start, as Rust checks it. */
export const MAX_DAILY = 100;

/** The fields of the dialog a kind of trigger uses. */
export function fieldsOf(when: When): { label: boolean; sentry: boolean; severity: boolean; path: boolean; outsiders: boolean } {
    return {
        label: when === 'github_issue' || when === 'linear_issue',
        sentry: when === 'sentry_error',
        severity: when === 'dependabot_alert',
        path: when === 'failed_webhook',
        outsiders: when === 'github_issue' || when === 'github_review',
    };
}

/** What the dialog says below its fields: a webhook needs no looking for. */
export function noteOf(when: When): string {
    return when === 'failed_webhook' ? 'Counts answers of 500 and up, and no answer.' : 'What’s there already starts nothing. Vixen looks every two minutes.';
}

/** What a trigger waits for, in words. */
export function describeTrigger(trigger: Pick<TriggerView, 'when' | 'label' | 'sentry_project' | 'severity' | 'webhook_path'>): string {
    switch (trigger.when) {
        case 'github_issue':
            return `GitHub issues labelled “${trigger.label}”`;
        case 'github_review':
            return 'GitHub reviews asked of you';
        case 'linear_issue':
            return `Linear issues labelled “${trigger.label}”`;
        case 'sentry_error':
            return `New Sentry errors in ${trigger.sentry_project}`;
        case 'failed_ci':
            return 'CI failures on the base branch';
        case 'dependabot_alert':
            return trigger.severity === 'critical' ? 'Critical Dependabot alerts' : `Dependabot alerts rated ${trigger.severity} or worse`;
        case 'failed_webhook':
            return trigger.webhook_path ? `Failed webhooks to ${trigger.webhook_path}` : 'Failed webhooks';
    }
}

/** The line under a trigger's name: what it waits for, for which project, and what it last did. */
export function triggerSummary(trigger: TriggerView, projectName: string | null, now: Date): string {
    const parts = [describeTrigger(trigger), projectName ?? 'project removed'];
    if (!trigger.on) return [...parts, 'off'].join(' · ');
    if (trigger.last_error) return [...parts, `failed: ${trigger.last_error}`].join(' · ');
    if (trigger.waiting) parts.push(`${trigger.waiting} ${trigger.waiting === 1 ? 'waits' : 'wait'} until tomorrow`);
    if (trigger.left_alone) parts.push(`${trigger.left_alone} from outside the project left alone`);
    parts.push(trigger.last_run ? `last started ${whenText(trigger.last_run, now)}` : 'nothing started yet');
    return parts.join(' · ');
}

/** A new trigger's fields. It plans first, as others wrote what its tasks are about. */
export function draftTrigger(projectId: string): TriggerInput {
    return {
        id: '',
        name: '',
        project_id: projectId,
        prompt: PROMPTS.github_issue,
        when: 'github_issue',
        label: '',
        sentry_project: '',
        severity: 'high',
        webhook_path: '',
        outsiders: false,
        plan_first: true,
        daily_limit: 5,
        on: true,
    };
}

/** What picking another kind makes of the prompt and Plan first: what the user wrote stays. */
export function switchKind(when: When, prompt: string): { prompt: string; planFirst: boolean } {
    const untouched = !prompt.trim() || Object.values(PROMPTS).includes(prompt.trim());
    // A review changes nothing, so there's nothing to plan.
    return { prompt: untouched ? PROMPTS[when] : prompt, planFirst: when !== 'github_review' };
}

/** Why Vixen would refuse to save the trigger, as Rust checks it, or null when it's fine. */
export function triggerProblem(input: TriggerInput, projectIds: string[]): string | null {
    const name = input.name.trim();
    if (!name || Array.from(name).length > 60) return 'Give the trigger a name of up to 60 characters.';
    if (input.on && !projectIds.includes(input.project_id)) return 'Pick a project for the trigger.';
    const fields = fieldsOf(input.when);
    const label = input.label.trim();
    if (fields.label && (!label || Array.from(label).length > 100 || label.includes(','))) return 'Write the one label an issue needs, such as agent.';
    if (fields.sentry && !/^[\w-]+\/[\w-]+$/.test(input.sentry_project.trim())) return 'Write the Sentry project as organization/project, such as acme/shop.';
    if (fields.path && Array.from(input.webhook_path.trim()).length > 200) return 'Write at most 200 characters of the webhook’s path, such as /webhooks/stripe.';
    const prompt = input.prompt.trim();
    if (!prompt || Array.from(prompt).length > 20_000) return 'A trigger needs a prompt, of up to 20,000 characters.';
    if (!Number.isInteger(input.daily_limit) || input.daily_limit < 1 || input.daily_limit > MAX_DAILY) return `Pick between 1 and ${MAX_DAILY} tasks a day.`;
    return null;
}
