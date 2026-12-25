import { expect, test } from 'vitest';
import { continuable, continueItems } from '../continue-logic.ts';
import { Palette } from '../palette-logic.ts';
import type { AgentView } from '../rust/AgentView.ts';
import { shortcutsFrom } from '../shortcuts-logic.ts';
import { agent } from './fixtures.ts';

const cut = (id: string, fields: Partial<AgentView> = {}) => agent({ id, interrupted: true, ...fields });
const two = [cut('a'), cut('b')];

test('continuing all is offered from two interrupted tasks on', () => {
    expect(continuable([])).toBe(0);
    expect(continuable([cut('a'), agent({ id: 'b' })])).toBe(0);
    expect(continuable(two)).toBe(2);
});

test('tasks that can’t go on, went on or wait already aren’t counted', () => {
    const others = [
        cut('working', { status: 'working' }),
        cut('waiting', { waits_to_continue: true }),
        cut('limited', { limit_wait: { until: 1, whole_plan: true } }),
        cut('side', { side_of: 'a' }),
        cut('held', { on_hold: { at: '2026-12-15T09:00:00+01:00', until: null } }),
        cut('worker of the held one', { parent_id: 'held' }),
        cut('spent', { budget_usd: 1, cost_usd: 1 }),
    ];
    expect(continuable([...two, ...others])).toBe(2);
    expect(continuable([cut('a'), ...others])).toBe(0);
});

test('what was spent beside a task counts towards its limit', () => {
    const tasks = [cut('a', { budget_usd: 1, cost_usd: 0.5 }), cut('b')];
    expect(continuable(tasks)).toBe(2);
    expect(continuable(tasks, (task) => ({ ...task, cost_usd: task.cost_usd + 0.5 }))).toBe(0);
});

test('⌘K offers it after New task, so Enter still starts one, and finds it by its words', () => {
    const labels = (query: string, count: number) => Palette.mainItems(shortcutsFrom({}), [], [], query, [], [], [], [], [], continueItems(count)).map((item) => item.label);
    expect(labels('', 3).slice(0, 2)).toEqual(['New task', 'Continue all 3 interrupted tasks']);
    expect(labels('continue', 3)).toEqual(['Continue all 3 interrupted tasks']);
    expect(labels('continue', 0)).toEqual([]);
});
