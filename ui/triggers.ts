/**
 * Triggers on the Settings page: tasks that start when something happens on GitHub, in Linear, in
 * Sentry or to a webhook, with a dialog to make and change them.
 */

import { $, call, escapeHtml, showDialog, toast } from './app.ts';
import type { Project } from './rust/Project.ts';
import type { Severity } from './rust/Severity.ts';
import type { TriggerInput } from './rust/TriggerInput.ts';
import type { TriggerView } from './rust/TriggerView.ts';
import type { When } from './rust/When.ts';
import { projectChoices } from './schedules-logic.ts';
import { numberFieldHtml } from './number-field.ts';
import { selectMenuHtml } from './select-menu.ts';
import { MAX_DAILY, SEVERITIES, WHENS, fieldsOf, noteOf, switchKind, triggerProblem, triggerSummary } from './triggers-logic.ts';

/** The Settings rows: each trigger with its switch and button, then one to add another. */
export function triggersHtml(triggers: TriggerView[], projects: Project[]): string {
    const now = new Date();
    const projectName = (id: string) => projects.find((project) => project.id === id)?.name ?? null;
    const rows = triggers.map(
        (trigger) => `
            <div class="settings-row" data-row="trigger:${escapeHtml(trigger.id)}">
                <div class="settings-text">
                    <div class="settings-label">${escapeHtml(trigger.name)}</div>
                    <div class="settings-help ${trigger.on && trigger.last_error ? 'error-text' : ''}" data-unsearched>${escapeHtml(triggerSummary(trigger, projectName(trigger.project_id), now))}</div>
                </div>
                <div class="settings-control schedule-actions">
                    <button class="button" type="button" data-trigger-edit="${escapeHtml(trigger.id)}">Edit</button>
                    <button class="toggle ${trigger.on ? 'on' : ''}" type="button" role="switch" aria-checked="${trigger.on}" aria-label="${escapeHtml(`${trigger.name} on`)}" data-trigger-toggle="${escapeHtml(trigger.id)}"><span></span></button>
                </div>
            </div>`,
    );
    const add = `
        <div class="settings-row" data-row="new-trigger" data-words="event automatic github issue label review linear sentry error ci workflow actions failed dependabot security alert webhook">
            <div class="settings-text">
                <div class="settings-label">${triggers.length ? 'Another trigger' : 'Triggers'}</div>
                <div class="settings-help">${projects.length ? 'Start a task for a new issue, review request or failure.' : 'Add a project first, to start tasks in it.'}</div>
            </div>
            <div class="settings-control"><button class="button" type="button" data-trigger-new ${projects.length ? '' : 'disabled title="Add a project first."'}>New Trigger</button></div>
        </div>`;
    return rows.join('') + add;
}

/** The fields a trigger is saved with, from a trigger shown on the page. */
export function triggerInputOf(trigger: TriggerView): TriggerInput {
    const { id, name, project_id, prompt, when, label, sentry_project, severity, webhook_path, outsiders, plan_first, daily_limit, on } = trigger;
    return { id, name, project_id, prompt, when, label, sentry_project, severity, webhook_path, outsiders, plan_first, daily_limit, on };
}

/** Make, change or remove a trigger in a dialog. The triggers as saved, or null when the user cancelled. */
export async function editTrigger(input: TriggerInput, projects: Project[]): Promise<TriggerView[] | null> {
    const shown = fieldsOf(input.when);
    const result = await showDialog({
        title: input.id ? 'Edit trigger' : 'New trigger',
        body: `
            <div class="form-stack">
                <div class="field-row">
                    <label class="field">
                        <span class="field-label">Name</span>
                        <input class="input" id="trg-name" value="${escapeHtml(input.name)}" placeholder="Fix reported bugs">
                    </label>
                    <div class="field">
                        <span class="field-label">Project</span>
                        ${selectMenuHtml({ id: 'trg-project', name: 'Project', value: input.project_id, options: projectChoices(input.project_id, projects) })}
                    </div>
                </div>
                <div class="field-row">
                    <div class="field">
                        <span class="field-label">When</span>
                        ${selectMenuHtml({ id: 'trg-when', name: 'When', value: input.when, options: WHENS })}
                    </div>
                    <label class="field" id="trg-label-field" ${shown.label ? '' : 'hidden'}>
                        <span class="field-label">Label</span>
                        <input class="input" id="trg-label" value="${escapeHtml(input.label)}" placeholder="agent" autocapitalize="off" autocorrect="off" spellcheck="false">
                    </label>
                    <label class="field" id="trg-sentry-field" ${shown.sentry ? '' : 'hidden'}>
                        <span class="field-label">Sentry project</span>
                        <input class="input" id="trg-sentry" value="${escapeHtml(input.sentry_project)}" placeholder="organization/project" autocapitalize="off" autocorrect="off" spellcheck="false">
                    </label>
                    <div class="field" id="trg-severity-field" ${shown.severity ? '' : 'hidden'}>
                        <span class="field-label">Lowest severity</span>
                        ${selectMenuHtml({ id: 'trg-severity', name: 'Lowest severity', value: input.severity, options: SEVERITIES })}
                    </div>
                    <label class="field" id="trg-path-field" ${shown.path ? '' : 'hidden'}>
                        <span class="field-label">Path contains</span>
                        <input class="input" id="trg-path" value="${escapeHtml(input.webhook_path)}" placeholder="any path" autocapitalize="off" autocorrect="off" spellcheck="false">
                    </label>
                </div>
                <label class="field">
                    <span class="field-label">Prompt</span>
                    <textarea class="input" id="trg-prompt" rows="3">${escapeHtml(input.prompt)}</textarea>
                </label>
                <div class="form-card">
                <div class="field-inline">
                    <span class="field-text"><span class="field-label">Tasks a day at most</span></span>
                    ${numberFieldHtml({ id: 'trg-limit', name: 'Tasks a day at most', value: input.daily_limit, min: 1, max: MAX_DAILY })}
                </div>
                <label class="field-inline">
                    <span class="field-text"><span class="field-label">Plan first</span>
                    <span class="field-help">Changes nothing until you approve the plan.</span></span>
                    <input type="checkbox" role="switch" id="trg-plan" ${input.plan_first ? 'checked' : ''}>
                </label>
                <label class="field-inline" id="trg-outsiders-field" ${shown.outsiders ? '' : 'hidden'}>
                    <span class="field-text"><span class="field-label">Also from people outside the project</span>
                    <span class="field-help">Anyone’s text then reaches your agent.</span></span>
                    <input type="checkbox" role="switch" id="trg-outsiders" ${input.outsiders ? 'checked' : ''}>
                </label>
                </div>
                <span class="field-help" id="trg-note">${noteOf(input.when)}</span>
            </div>`,
        actions: [
            ...(input.id ? [{ label: 'Remove', value: 'remove', className: 'button-danger' }] : []),
            { label: 'Cancel', value: null },
            { label: input.id ? 'Save' : 'Add Trigger', value: 'save', className: 'button-primary' },
        ],
    });
    if (!result) return null;
    if (result.action === 'remove') return call<TriggerView[]>('delete_trigger', { id: input.id });
    const value = (selector: string) => $<HTMLInputElement>(selector)?.value ?? '';
    const checked = (selector: string) => $<HTMLInputElement>(selector)?.checked ?? false;
    const saved: TriggerInput = {
        ...input,
        name: value('#trg-name').trim(),
        project_id: value('#trg-project'),
        prompt: value('#trg-prompt').trim(),
        when: value('#trg-when') as When,
        label: value('#trg-label').trim(),
        sentry_project: value('#trg-sentry').trim(),
        severity: value('#trg-severity') as Severity,
        webhook_path: value('#trg-path').trim(),
        outsiders: checked('#trg-outsiders'),
        plan_first: checked('#trg-plan'),
        daily_limit: Number(value('#trg-limit')),
    };
    // Refused: ask again, with what was typed, until it can be saved.
    const problem = triggerProblem(
        saved,
        projects.map((project) => project.id),
    );
    if (problem) {
        toast(problem, 'error');
        return editTrigger(saved, projects);
    }
    return call<TriggerView[]>('save_trigger', { trigger: saved });
}

/** Show only the fields the picked kind uses, while the dialog is open. */
export function bindTriggerDialog(): void {
    document.addEventListener('change', (event) => {
        if (!(event.target instanceof HTMLInputElement) || event.target.id !== 'trg-when') return;
        const when = event.target.value as When;
        const fields = fieldsOf(when);
        for (const [selector, shown] of [
            ['#trg-label-field', fields.label],
            ['#trg-sentry-field', fields.sentry],
            ['#trg-severity-field', fields.severity],
            ['#trg-path-field', fields.path],
            ['#trg-outsiders-field', fields.outsiders],
        ] as const) {
            const field = $(selector);
            if (field) field.hidden = !shown;
        }
        const note = $('#trg-note');
        if (note) note.textContent = noteOf(when);
        const prompt = $<HTMLTextAreaElement>('#trg-prompt');
        const plan = $<HTMLInputElement>('#trg-plan');
        if (!prompt || !plan) return;
        const now = switchKind(when, prompt.value);
        prompt.value = now.prompt;
        plan.checked = now.planFirst;
    });
}
