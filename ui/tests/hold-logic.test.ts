import { expect, test } from 'vitest';
import { byReturn, canHold, heldBy, holdLabel, holdLine, returnTime, snoozeChoices } from '../hold-logic.ts';
import { agent } from './fixtures.ts';

/** A moment on this Mac's clock; December 16, 2026 is a Wednesday. */
const at = (day: number, hour: number, minute = 0) => new Date(2026, 11, day, hour, minute);
const choices = (now: Date) => snoozeChoices(now).map(({ label, until }) => [label, until.getTime()]);

test('a task can be snoozed for an hour, until the evening, tomorrow or next Monday', () => {
    expect(choices(at(16, 10, 30))).toStrictEqual([
        ['In 1 Hour', at(16, 11, 30).getTime()],
        ['This Evening', at(16, 18).getTime()],
        ['Tomorrow Morning', at(17, 9).getTime()],
        ['Next Monday', at(21, 9).getTime()],
    ]);
});

test('the evening is only offered while it is more than an hour away, and Monday once', () => {
    const labels = (now: Date) => snoozeChoices(now).map(({ label }) => label);
    expect(labels(at(16, 17))).toStrictEqual(['In 1 Hour', 'Tomorrow Morning', 'Next Monday']);
    expect(labels(at(16, 23))).toStrictEqual(['In 1 Hour', 'Tomorrow Morning', 'Next Monday']);
    expect(labels(at(20, 10)), 'on a Sunday, tomorrow is Monday').toStrictEqual(['In 1 Hour', 'This Evening', 'Tomorrow Morning']);
    expect(snoozeChoices(at(21, 8)).at(-1)?.until, 'on a Monday, the next one').toStrictEqual(at(28, 9));
    expect(snoozeChoices(at(31, 10))[2].until, 'into the next year').toStrictEqual(new Date(2027, 0, 1, 9));
});

test('every time offered is still to come', () => {
    for (let hour = 0; hour < 24 * 8; hour++) {
        const now = at(14, hour, 59);
        for (const { label, until } of snoozeChoices(now)) expect(until > now, `${label} at ${now.toISOString()}`).toBe(true);
    }
});

test('a snoozed task says when it returns, with the day unless that is today', () => {
    const now = at(16, 10);
    const time = (date: Date) => date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    expect(returnTime(at(16, 18), now)).toBe(time(at(16, 18)));
    expect(returnTime(at(17, 9), now)).toBe(`tomorrow ${time(at(17, 9))}`);
    expect(returnTime(at(21, 9), now)).toContain('21');
    const hold = { at: now.toISOString(), until: at(17, 9).toISOString() };
    expect(holdLabel(hold, now)).toMatch(/^Tomorrow /);
    expect(holdLine(hold, now)).toMatch(/^Snoozed until tomorrow /);
    expect(holdLabel({ ...hold, until: null }, now)).toBe('On hold');
    expect(holdLine({ ...hold, until: null }, now)).toBe('On hold until you bring it back.');
});

test('a team is on hold with the task at its top', () => {
    const lead = agent({ id: 'lead', on_hold: { at: '2026-12-16T10:00:00Z', until: null } });
    const worker = agent({ id: 'worker', parent_id: 'lead' });
    const reviewer = agent({ id: 'reviewer', parent_id: 'worker' });
    const agents = [lead, worker, reviewer];
    expect(heldBy(reviewer, agents)?.id).toBe('lead');
    expect(heldBy(lead, agents)?.id).toBe('lead');
    expect(heldBy(worker, [worker]), 'one whose lead is gone').toBe(null);
    const loop = [agent({ id: 'a', parent_id: 'b' }), agent({ id: 'b', parent_id: 'a' })];
    expect(heldBy(loop[0], loop)).toBe(null);
});

test('a task can be put on hold only while nobody in its team is busy', () => {
    expect(canHold([agent({ status: 'idle' }), agent({ status: 'failed' }), agent({ status: 'queued' })])).toBe(true);
    for (const status of ['working', 'needs_you', 'preparing'] as const) expect(canHold([agent(), agent({ status })]), status).toBe(false);
});

test('tasks on hold are listed by when they return, those without a time last', () => {
    const held = (id: string, day: number, until: string | null) => agent({ id, on_hold: { at: `2026-12-${day}T10:00:00Z`, until } });
    // The same moments written in other time zones still sort by time.
    const agents = [held('old', 10, null), held('later', 11, '2026-12-20T09:00:00Z'), held('new', 12, null), held('sooner', 13, '2026-12-20T09:30:00+01:00')];
    expect(agents.sort(byReturn).map(({ id }) => id)).toStrictEqual(['sooner', 'later', 'new', 'old']);
});
