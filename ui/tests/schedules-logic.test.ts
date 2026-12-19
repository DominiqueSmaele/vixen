import { expect, test } from 'vitest';
import type { ScheduleView } from '../rust/ScheduleView.ts';
import { describeRepeat, draftSchedule, projectChoices, scheduleSummary, whenText } from '../schedules-logic.ts';

function schedule(fields: Partial<ScheduleView> = {}): ScheduleView {
    return {
        id: 's1',
        name: 'Update dependencies',
        project_id: 'shop',
        prompt: 'Update the dependencies and fix what breaks.',
        repeat: 'daily',
        time: '09:00',
        weekday: 1,
        on: true,
        created_at: '2026-12-01T10:00:00+01:00',
        last_run: null,
        last_error: null,
        last_agent: null,
        next_run: null,
        ...fields,
    };
}

test('how often a schedule starts reads as a sentence for each kind', () => {
    expect(describeRepeat(schedule())).toBe('Every day at 09:00');
    expect(describeRepeat(schedule({ repeat: 'weekdays', time: '08:30' }))).toBe('Every weekday at 08:30');
    expect(describeRepeat(schedule({ repeat: 'weekly', weekday: 5, time: '17:00' }))).toBe('Every Friday at 17:00');
    expect(describeRepeat(schedule({ repeat: 'hourly', time: '00:15' }))).toBe('Every hour at :15');
});

test('the next run says today, tomorrow, the weekday within a week, or the date', () => {
    const now = new Date(2026, 11, 18, 10, 0);
    expect(whenText(new Date(2026, 11, 18, 17, 0).toISOString(), now)).toBe('today at 17:00');
    expect(whenText(new Date(2026, 11, 19, 9, 0).toISOString(), now)).toBe('tomorrow at 09:00');
    expect(whenText(new Date(2026, 11, 21, 9, 5).toISOString(), now)).toBe('Monday at 09:05');
    expect(whenText(new Date(2026, 11, 28, 9, 0).toISOString(), now)).toBe('28 Dec at 09:00');
});

test('a schedule’s summary names its project and what comes next, or why its last run failed', () => {
    const now = new Date(2026, 11, 18, 10, 0);
    const next = new Date(2026, 11, 19, 9, 0).toISOString();
    expect(scheduleSummary(schedule({ next_run: next }), 'shop', now)).toBe('Every day at 09:00 · shop · next tomorrow at 09:00');
    expect(scheduleSummary(schedule({ on: false }), null, now)).toBe('Every day at 09:00 · project removed · off');
    expect(scheduleSummary(schedule({ next_run: next, last_error: 'That project is gone.' }), 'shop', now)).toContain('last run failed: That project is gone.');
});

test('a schedule made from the composer takes its first line as the name', () => {
    expect(draftSchedule('shop', '  Triage failing tests\nThen fix the easy ones.')).toEqual({
        id: '',
        name: 'Triage failing tests',
        project_id: 'shop',
        prompt: 'Triage failing tests\nThen fix the easy ones.',
        repeat: 'daily',
        time: '09:00',
        weekday: 1,
        on: true,
    });
});

test('a schedule whose project was removed says so instead of picking another project', () => {
    const projects = [
        { id: 'shop', name: 'Shop' },
        { id: 'blog', name: 'Blog' },
    ];
    expect(projectChoices('blog', projects).map((choice) => [choice.label, choice.selected])).toEqual([
        ['Shop', false],
        ['Blog', true],
    ]);
    expect(projectChoices('gone', projects)[0]).toEqual({ value: '', label: 'Project removed', selected: true, disabled: true });
});
