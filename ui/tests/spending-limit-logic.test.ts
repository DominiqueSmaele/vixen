import { expect, test } from 'vitest';
import { CUSTOM, isLimitKey, limitLine, limitOptions, parseAmount, reachedLabel } from '../spending-limit-logic.ts';
import { agent } from './fixtures.ts';

const daily = { period: 'day', limit_usd: 20 } as const;

test('the limits offer amounts, no limit and one of your own, which is then listed too', () => {
    expect(limitOptions('daily_limit', '').map((option) => option.label)).toStrictEqual(['No limit', '$10', '$20', '$50', '$100', 'Custom…']);
    expect(limitOptions('daily_limit', '20')).toHaveLength(6);
    expect(limitOptions('weekly_limit', '75').map((option) => option.value)).toStrictEqual(['', '50', '75', '100', '200', '500', CUSTOM]);
    expect([isLimitKey('daily_limit'), isLimitKey('agent_budget'), isLimitKey(undefined)]).toStrictEqual([true, false, false]);
});

test('an amount is saved the same however it is typed, and only when it is one', () => {
    expect(['25', ' $25 ', '7.5', '7,50', '025', '20.00', '0.01'].map(parseAmount)).toStrictEqual(['25', '25', '7.50', '7.50', '25', '20', '0.01']);
    for (const typed of ['', '0', '0.00', '-5', 'NaN', 'Infinity', '1e3', '1.234', '1000001', 'ten']) expect(parseAmount(typed), typed).toBeNull();
});

test('a limit says which one it is and how much', () => {
    expect(reachedLabel(daily)).toBe('The daily limit of $20 is reached.');
    expect(reachedLabel({ period: 'week', limit_usd: 7.5 })).toBe('The weekly limit of $7.50 is reached.');
});

test('a task says the limit holds it, unless it works or waits for something else', () => {
    for (const status of ['queued', 'idle', 'failed'] as const) expect(limitLine(agent({ status }), daily)?.offer, status).toBe(true);
    for (const status of ['working', 'needs_you', 'preparing'] as const) expect(limitLine(agent({ status }), daily), status).toBeNull();
    expect(limitLine(agent({ status: 'queued', after: 'other' }), daily), 'waits for a merge').toBeNull();
    expect(limitLine(agent({ status: 'idle' }), null)).toBeNull();
    const held = agent({ status: 'idle', limit_wait: { until: 1, whole_plan: false, spending: true } });
    expect(limitLine(held, null)).toStrictEqual({ text: 'Held by the spending limit. Goes on in a moment.', offer: false });
    expect(limitLine(agent({ status: 'idle', limit_wait: { until: 1, whole_plan: true } }), daily), 'the Claude limit is another one').toBeNull();
});

test('a held task that spent its own limit doesn’t say it goes on in a moment', () => {
    const held = agent({ status: 'idle', limit_wait: { until: 1, whole_plan: false, spending: true } });
    expect(limitLine(held, null, true)).toBeNull();
    expect(limitLine(held, daily, true)?.offer, 'the limit for all agents stops it first').toBe(true);
});
