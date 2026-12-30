import { expect, test } from 'vitest';
import type { ScheduleView } from '../rust/ScheduleView.ts';
import { describeRepeat, draftSchedule, projectChoices, repeatPreview, scheduleProblem, scheduleSummary, whenText } from '../schedules-logic.ts';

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
        overlap: false,
        created_at: '2026-12-01T10:00:00+01:00',
        last_run: null,
        last_error: null,
        last_agent: null,
        last_skipped: null,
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

test('the dialog says what its fields add up to, or what to write when the time can’t be read', () => {
    expect(repeatPreview('weekly', 5, '17:30')).toBe('Every Friday at 17:30, while Vixen is open.');
    expect(repeatPreview('hourly', 1, '09:15')).toBe('Every hour at :15, while Vixen is open.');
    expect(repeatPreview('daily', 1, null)).toBe('Write a time, such as 09:00 or 5:30 pm.');
    expect(repeatPreview('hourly', 1, null)).toBe('Write the minutes past the hour, such as :15.');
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
    const skipped = scheduleSummary(schedule({ next_run: next, last_skipped: 'Skipped a run, as “Tidy up” isn’t done yet.' }), 'shop', now);
    expect(skipped, 'a skip is no failure').not.toContain('failed');
    expect(skipped).toContain('Skipped a run, as “Tidy up” isn’t done yet · next');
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
        overlap: false,
    });
});

test('a long first line is cut to sixty characters without splitting an emoji', () => {
    const name = draftSchedule('shop', `${'a'.repeat(59)}🚀 and the rest`).name;
    expect(name).toBe(`${'a'.repeat(59)}🚀`);
    expect(Array.from(name)).toHaveLength(60);
    expect(name, 'no half of a pair left').not.toMatch(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])/);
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
    expect(projectChoices('gone', projects)[0], 'its id is kept, not lost on saving').toEqual({ value: 'gone', label: 'Project removed', selected: true, disabled: true });
});

test('a schedule is refused here for what Vixen would refuse it for, so the dialog can ask again', () => {
    const good = { ...draftSchedule('shop', 'Update the dependencies.'), name: 'Dependencies' };
    expect(scheduleProblem(good, ['shop'])).toBeNull();
    expect(scheduleProblem({ ...good, name: '  ' }, ['shop'])).toContain('name');
    expect(scheduleProblem({ ...good, name: 'x'.repeat(61) }, ['shop'])).toContain('60 characters');
    expect(scheduleProblem(good, ['blog'])).toBe('Pick a project for the schedule.');
    expect(scheduleProblem({ ...good, on: false }, ['blog']), 'one that is off can wait for a project, as Vixen allows').toBeNull();
    expect(scheduleProblem({ ...good, prompt: '😀'.repeat(20_000) }, ['shop']), 'counted in characters, as the message says').toBeNull();
    expect(scheduleProblem({ ...good, prompt: 'x'.repeat(20_001) }, ['shop'])).toContain('20,000');
    expect(scheduleProblem({ ...good, prompt: '' }, ['shop'])).toContain('prompt');
    expect(scheduleProblem({ ...good, time: '24:00' }, ['shop'])).toContain('09:00');
    expect(scheduleProblem({ ...good, time: '9:05' }, ['shop'])).toBeNull();
    expect(scheduleProblem({ ...good, time: '' }, ['shop']), 'a cleared time is asked for, not made 09:00').toContain('Write the time');
    expect(scheduleProblem({ ...good, weekday: 0 }, ['shop'])).toContain('day of the week');
});
