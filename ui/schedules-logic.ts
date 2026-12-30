/**
 * Schedules as the Settings page says them: how often each starts and when next, in words.
 */

import type { Repeat } from './rust/Repeat.ts';
import type { ScheduleInput } from './rust/ScheduleInput.ts';
import type { ScheduleView } from './rust/ScheduleView.ts';

export const REPEATS: { value: Repeat; label: string }[] = [
    { value: 'hourly', label: 'Every hour' },
    { value: 'daily', label: 'Every day' },
    { value: 'weekdays', label: 'Every weekday' },
    { value: 'weekly', label: 'Every week' },
];

/** The days of the week as the schedule numbers them, Monday first. */
export const WEEKDAYS = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];

/** "Every weekday at 09:00", "Every hour at :15", "Every Friday at 17:00". */
export function describeRepeat(schedule: Pick<ScheduleView, 'repeat' | 'time' | 'weekday'>): string {
    const time = schedule.time;
    switch (schedule.repeat) {
        case 'hourly':
            return `Every hour at :${time.split(':')[1] ?? '00'}`;
        case 'daily':
            return `Every day at ${time}`;
        case 'weekdays':
            return `Every weekday at ${time}`;
        case 'weekly':
            return `Every ${WEEKDAYS[schedule.weekday - 1] ?? 'Monday'} at ${time}`;
    }
}

/** What the schedule in the dialog does, in words, as its fields change; `time` is null while it can't be read. */
export function repeatPreview(repeat: Repeat, weekday: number, time: string | null): string {
    if (time) return `${describeRepeat({ repeat, weekday, time })}, while Vixen is open.`;
    return repeat === 'hourly' ? 'Write the minutes past the hour, such as :15.' : 'Write a time, such as 09:00 or 5:30 pm.';
}

/** A moment to come, by how far off it is: "today at 09:00", "tomorrow at 09:00", "Monday at 09:00", "28 Dec at 09:00". */
export function whenText(iso: string, now: Date): string {
    const at = new Date(iso);
    const time = `${String(at.getHours()).padStart(2, '0')}:${String(at.getMinutes()).padStart(2, '0')}`;
    const day = (date: Date) => new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
    const days = Math.round((day(at) - day(now)) / 86_400_000);
    if (days === 0) return `today at ${time}`;
    if (days === 1) return `tomorrow at ${time}`;
    if (days > 1 && days < 7) return `${WEEKDAYS[(at.getDay() + 6) % 7]} at ${time}`;
    return `${at.getDate()} ${at.toLocaleString('en-GB', { month: 'short' })} at ${time}`;
}

/** The line under a schedule's name: how often, for which project, and what comes next. */
export function scheduleSummary(schedule: ScheduleView, projectName: string | null, now: Date): string {
    const parts = [describeRepeat(schedule), projectName ?? 'project removed'];
    if (schedule.last_error) parts.push(`last run failed: ${schedule.last_error}`);
    else if (schedule.next_run) {
        // Skipped on purpose, as the task before it isn't done: said, and what comes next too.
        if (schedule.last_skipped) parts.push(schedule.last_skipped.replace(/\.$/, ''));
        parts.push(`next ${whenText(schedule.next_run, now)}`);
    } else if (!schedule.on) parts.push('off');
    return parts.join(' · ');
}

/** A new schedule's fields: the prompt typed in the composer, daily at nine. */
export function draftSchedule(projectId: string, prompt: string): ScheduleInput {
    // By characters, as Rust counts them: cutting by UTF-16 units could split an emoji in two.
    const name = Array.from(prompt.trim().split('\n')[0] ?? '')
        .slice(0, 60)
        .join('')
        .trim();
    return { id: '', name, project_id: projectId, prompt: prompt.trim(), repeat: 'daily', time: '09:00', weekday: 1, on: true, overlap: false };
}

/** The dialog's project choices. A project that was removed shows as such, keeping its id: a schedule that's off can still be saved with it. */
export function projectChoices(projectId: string, projects: { id: string; name: string }[]): { value: string; label: string; selected: boolean; disabled: boolean }[] {
    const choices = projects.map((project) => ({ value: project.id, label: project.name, selected: project.id === projectId, disabled: false }));
    if (projects.some((project) => project.id === projectId)) return choices;
    return [{ value: projectId, label: 'Project removed', selected: true, disabled: true }, ...choices];
}

/** Why Vixen would refuse to save the schedule, as Rust checks it, or null when it's fine. */
export function scheduleProblem(input: ScheduleInput, projectIds: string[]): string | null {
    const name = input.name.trim();
    if (!name || Array.from(name).length > 60) return 'Give the schedule a name of up to 60 characters.';
    // Only one that's on needs its project: one that's off can wait for another to be picked.
    if (input.on && !projectIds.includes(input.project_id)) return 'Pick a project for the schedule.';
    const prompt = input.prompt.trim();
    if (!prompt || Array.from(prompt).length > 20_000) return 'A schedule needs a prompt, of up to 20,000 characters.';
    const [hour, minute] = input.time.trim().split(':');
    const valid = (part: string | undefined, below: number) => part !== undefined && /^\d{1,2}$/.test(part) && Number(part) < below;
    if (!valid(hour, 24) || !valid(minute, 60)) return 'Write the time as hours and minutes, such as 09:00.';
    if (!Number.isInteger(input.weekday) || input.weekday < 1 || input.weekday > 7) return 'Pick the day of the week it starts on.';
    return null;
}
