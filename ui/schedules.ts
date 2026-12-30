/**
 * Schedules on the Settings page: tasks that start on their own, with a dialog to make and
 * change them, also opened from the composer's + menu with what's typed there.
 */

import { $, call, escapeHtml, showDialog, toast } from './app.ts';
import type { Project } from './rust/Project.ts';
import type { ScheduleInput } from './rust/ScheduleInput.ts';
import type { ScheduleView } from './rust/ScheduleView.ts';
import { selectMenuHtml } from './select-menu.ts';
import { REPEATS, WEEKDAYS, describeRepeat, draftSchedule, projectChoices, repeatPreview, scheduleProblem, scheduleSummary } from './schedules-logic.ts';
import { setMinutesOnly, timePickerHtml, timeValue } from './time-picker.ts';

/** The Settings rows: each schedule with its switch and buttons, then one to add another. */
export function schedulesHtml(schedules: ScheduleView[], projects: Project[]): string {
    const now = new Date();
    const projectName = (id: string) => projects.find((project) => project.id === id)?.name ?? null;
    const rows = schedules.map(
        (schedule) => `
            <div class="settings-row" data-schedule="${escapeHtml(schedule.id)}" data-row="schedule:${escapeHtml(schedule.id)}">
                <div class="settings-text">
                    <div class="settings-label">${escapeHtml(schedule.name)}</div>
                    <div class="settings-help ${schedule.last_error ? 'error-text' : ''}" data-unsearched>${escapeHtml(scheduleSummary(schedule, projectName(schedule.project_id), now))}</div>
                </div>
                <div class="settings-control schedule-actions">
                    <button class="button" type="button" data-schedule-run="${escapeHtml(schedule.id)}">Run Now</button>
                    <button class="button" type="button" data-schedule-edit="${escapeHtml(schedule.id)}">Edit</button>
                    <button class="toggle ${schedule.on ? 'on' : ''}" type="button" role="switch" aria-checked="${schedule.on}" aria-label="${escapeHtml(`${schedule.name} on`)}" data-schedule-toggle="${escapeHtml(schedule.id)}"><span></span></button>
                </div>
            </div>`,
    );
    const add = `
        <div class="settings-row" data-row="new-schedule" data-words="cron recurring repeat automatic">
            <div class="settings-text">
                <div class="settings-label">${schedules.length ? 'Another schedule' : 'Schedules'}</div>
                <div class="settings-help">${projects.length ? 'Start a task from a prompt every hour, day or week.' : 'Add a project first, to schedule tasks in it.'}</div>
            </div>
            <div class="settings-control"><button class="button" type="button" data-schedule-new ${projects.length ? '' : 'disabled title="Add a project first."'}>New Schedule</button></div>
        </div>`;
    return rows.join('') + add;
}

/** The schedule's time, or null when what was typed isn't one. */
const scheduleTime = ({ time }: { time: string }) => (/^\d{2}:\d{2}$/.test(time) && time < '24:00' && time.slice(3) < '60' ? time : null);

/** The fields a schedule is saved with, from a schedule shown on the page. */
export function inputOf(schedule: ScheduleView): ScheduleInput {
    const { id, name, project_id, prompt, repeat, time, weekday, on, overlap } = schedule;
    return { id, name, project_id, prompt, repeat, time, weekday, on, overlap };
}

/**
 * Make, change or remove a schedule in a dialog. The schedules as saved, or null when the user
 * cancelled.
 */
export async function editSchedule(input: ScheduleInput, projects: Project[]): Promise<ScheduleView[] | null> {
    const result = await showDialog({
        title: input.id ? 'Edit schedule' : 'New schedule',
        body: `
            <div class="form-stack">
                <div class="field-row">
                    <label class="field">
                        <span class="field-label">Name</span>
                        <input class="input" id="sch-name" value="${escapeHtml(input.name)}" placeholder="Update dependencies">
                    </label>
                    <div class="field">
                        <span class="field-label">Project</span>
                        ${selectMenuHtml({ id: 'sch-project', name: 'Project', value: input.project_id, options: projectChoices(input.project_id, projects) })}
                    </div>
                </div>
                <label class="field">
                    <span class="field-label">Prompt</span>
                    <textarea class="input" id="sch-prompt" rows="4" placeholder="Update the dependencies, run the tests and fix what breaks.">${escapeHtml(input.prompt)}</textarea>
                </label>
                <div class="field-row">
                    <div class="field">
                        <span class="field-label">Repeat</span>
                        ${selectMenuHtml({ id: 'sch-repeat', name: 'Repeat', value: input.repeat, options: REPEATS })}
                    </div>
                    <div class="field" id="sch-weekday-field" ${input.repeat === 'weekly' ? '' : 'hidden'}>
                        <span class="field-label">On</span>
                        ${selectMenuHtml({ id: 'sch-weekday', name: 'On', value: String(input.weekday), options: WEEKDAYS.map((day, index) => ({ value: String(index + 1), label: day })) })}
                    </div>
                    <div class="field">
                        <label class="field-label" for="sch-time">At</label>
                        ${timePickerHtml({ id: 'sch-time', value: input.time, minutesOnly: input.repeat === 'hourly' })}
                    </div>
                </div>
                <div class="form-card">
                    <div class="field-text"><span class="field-label" id="sch-preview" aria-live="polite">${escapeHtml(repeatPreview(input.repeat, input.weekday, scheduleTime(input)))}</span>
                    <span class="field-help">A run missed while it’s closed starts once it’s back.</span></div>
                    <label class="field-inline">
                        <span class="field-text"><span class="field-label">Allow overlapping runs</span>
                        <span class="field-help">Start a run even while the last one isn’t done.</span></span>
                        <input type="checkbox" role="switch" id="sch-overlap" ${input.overlap ? 'checked' : ''}>
                    </label>
                </div>
            </div>`,
        actions: [
            ...(input.id ? [{ label: 'Remove', value: 'remove', className: 'button-danger' }] : []),
            { label: 'Cancel', value: null },
            { label: input.id ? 'Save' : 'Add Schedule', value: 'save', className: 'button-primary' },
        ],
    });
    if (!result) return null;
    if (result.action === 'remove') {
        return call<ScheduleView[]>('delete_schedule', { id: input.id });
    }
    const value = (selector: string) => $<HTMLInputElement>(selector)?.value ?? '';
    const saved: ScheduleInput = {
        ...input,
        name: value('#sch-name').trim(),
        project_id: value('#sch-project'),
        prompt: value('#sch-prompt').trim(),
        repeat: value('#sch-repeat') as ScheduleInput['repeat'],
        weekday: Number(value('#sch-weekday') || 1),
        time: timeValue('sch-time'),
        overlap: $<HTMLInputElement>('#sch-overlap')?.checked ?? false,
    };
    // Refused: ask again, with what was typed, until it can be saved.
    const problem = scheduleProblem(
        saved,
        projects.map((project) => project.id),
    );
    if (problem) {
        toast(problem, 'error');
        return editSchedule(saved, projects);
    }
    return call<ScheduleView[]>('save_schedule', { schedule: saved });
}

/** While the dialog is open: ask for the day only for weekly schedules, and say what the fields add up to. */
export function bindScheduleDialog(): void {
    const changed = (event: Event) => {
        if (!(event.target instanceof HTMLInputElement) || !['sch-repeat', 'sch-weekday', 'sch-time'].includes(event.target.id)) return;
        const repeat = ($<HTMLInputElement>('#sch-repeat')?.value ?? 'daily') as ScheduleInput['repeat'];
        if (event.target.id === 'sch-repeat') {
            const field = $('#sch-weekday-field');
            if (field) field.hidden = repeat !== 'weekly';
            setMinutesOnly('sch-time', repeat === 'hourly');
        }
        const preview = $('#sch-preview');
        if (preview) preview.textContent = repeatPreview(repeat, Number($<HTMLInputElement>('#sch-weekday')?.value || 1), scheduleTime({ time: timeValue('sch-time') }));
    };
    document.addEventListener('change', changed);
    document.addEventListener('input', changed);
}

/** A new schedule from what's typed in the composer, with a toast to say when it runs: Settings isn't in view. */
export async function scheduleFromComposer(projectId: string, prompt: string, projects: Project[]): Promise<ScheduleView[] | null> {
    const before = new Set((await call<ScheduleView[]>('list_schedules')).map((schedule) => schedule.id));
    const schedules = await editSchedule(draftSchedule(projectId, prompt), projects);
    const added = schedules?.find((schedule) => !before.has(schedule.id));
    if (added) toast(`Scheduled ${describeRepeat(added).replace(/^Every/, 'every')}.`);
    return schedules;
}
