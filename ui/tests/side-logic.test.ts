import { expect, test } from 'vitest';
import { budgetState } from '../agents-logic.ts';
import { sideBeside, sideNews, sideStanding, splitSides, withSides } from '../side-logic.ts';
import { agent } from './fixtures.ts';

const task = agent({ id: 'task', cost_usd: 0.8, budget_usd: 1 });
const side = (fields = {}) => agent({ id: 'side', side_of: 'task', ...fields });

test('side conversations stay out of the task list and are found by their task', () => {
    const { tasks, sides } = splitSides([task, side(), agent({ id: 'other' })]);
    expect(tasks.map(({ id }) => id)).toEqual(['task', 'other']);
    expect(sideBeside(sides, 'task')?.id).toBe('side');
    expect(sideBeside(sides, 'other')).toBeNull();
    expect(sideBeside(sides, null)).toBeNull();
});

test('what a side conversation spends counts towards its task’s limit only', () => {
    const sides = [side({ cost_usd: 0.3 })];
    expect(budgetState(withSides(task, sides))).toMatchObject({ reached: true, label: '$1.10 of $1.00' });
    expect(withSides(agent({ id: 'other', cost_usd: 0.5 }), sides).cost_usd).toBe(0.5);
    expect(task.cost_usd, 'the task itself is left as it was').toBe(0.8);
});

test('the button marks an answer not seen yet and a question to approve', () => {
    expect(sideNews(null)).toBeNull();
    expect(sideNews(side())).toBeNull();
    expect(sideNews(side({ unseen: true, status: 'working' }))).toBeNull();
    expect(sideNews(side({ unseen: true }))).toContain('answer');
    expect(sideNews(side({ status: 'needs_you' }))).toContain('approval');
});

test('the overlay says what it waits for', () => {
    expect(sideStanding(null, false, false)).toBeNull();
    expect(sideStanding(null, true, false)).toBe('working');
    expect(sideStanding(side({ status: 'needs_you' }), true, true)).toBe('asks');
    expect(sideStanding(side({ status: 'working' }), false, true)).toBe('working');
    expect(sideStanding(side({ status: 'failed' }), false, false)).toBe('failed');
    expect(sideStanding(side({ status: 'failed' }), false, true)).toBe('limit');
    expect(sideStanding(side({ interrupted: true }), false, false)).toBe('interrupted');
    expect(sideStanding(side({ interrupted: true, limit_wait: { until: 1, whole_plan: true } }), false, false)).toBe('waits');
});
