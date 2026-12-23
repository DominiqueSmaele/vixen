import { expect, test } from 'vitest';
import type { History } from '../rust/History.ts';
import { Usage } from '../usage-logic.ts';

function history(fields: Partial<History> = {}): History {
    return {
        since: '2026-12-16',
        days: [],
        total_usd: 0,
        projects: [],
        providers: [],
        models: [],
        tasks: [],
        before_tasks_usd: 0,
        merged: 0,
        discarded: 0,
        code_map: { tokens: 0, cost_usd: 0 },
        ratings: [],
        ...fields,
    };
}

const days = (costs: number[]) => costs.map((cost_usd, index) => ({ day: `2026-12-${String(index + 1).padStart(2, '0')}`, cost_usd }));

test('the chart has a bar per day, as high as its share of the costliest day', () => {
    const bars = Usage.bars(history({ days: days([1, 0, 4]) }));
    expect(bars.map((bar) => [bar.label, bar.cost, bar.percent])).toEqual([
        ['1 Dec', '$1.00', 25],
        ['2 Dec', '$0', 0],
        ['3 Dec', '$4.00', 100],
    ]);
});

test('past ninety days the chart has a bar per week', () => {
    const long = Array.from({ length: 365 }, (_, index) => ({ day: `2026-01-01+${index}`, cost_usd: 1 }));
    const bars = Usage.bars(history({ days: long }));
    expect(bars).toHaveLength(53);
    // Weeks count back from today: the newest is whole, the oldest holds what's left.
    expect(bars.at(-1)).toMatchObject({ cost: '$7.00', percent: 100 });
    expect(bars[0]).toMatchObject({ cost: '$1.00', percent: 14 });
    expect(bars.at(-1)?.day).toBe('2026-01-01+358');
    expect(bars.at(-1)?.label.startsWith('Week of')).toBe(true);
    expect(bars[0]?.label.startsWith('Week of'), 'the oldest bar holds one day, not a week').toBe(false);
    const short = Usage.bars(history({ days: long.slice(0, 94) }));
    expect(short[0]?.label.startsWith('3 days from'), `${short[0]?.label}`).toBe(true);
});

test('a history that starts after the stretch asked for says when counting began', () => {
    expect(Usage.countedSince(history({ since: '2026-11-21', days: [{ day: '2026-12-18', cost_usd: 1 }] }))).toBe('Counted since 18 Dec');
    expect(Usage.countedSince(history({ since: '2026-12-18', days: [{ day: '2026-12-18', cost_usd: 1 }] })), 'recorded all along').toBeNull();
    expect(Usage.countedSince(history()), 'nothing to show').toBeNull();
});

test('spending from before tasks were counted reads as a line under the tasks, from a cent up', () => {
    expect(Usage.summary(history({ before_tasks_usd: 962.18 }), {}, {}).beforeTasks).toBe('$962.18 more from before tasks were counted');
    expect(Usage.summary(history({ before_tasks_usd: 0.004 }), {}, {}).beforeTasks, 'rounding, not spending').toBeNull();
    expect(Usage.summary(history(), {}, {}).beforeTasks).toBeNull();
});

test('a model is named by itself, or as its provider’s default', () => {
    const providers = { claude_code: 'Claude Code' };
    expect(Usage.modelLabel('claude_code/claude-opus-5-5', providers)).toBe('claude-opus-5-5');
    expect(Usage.modelLabel('claude_code/', providers)).toBe('Claude Code default');
    expect(Usage.modelLabel('gone/', providers)).toBe('gone default');
});

test('the merge rate counts the tasks that finished, and says nothing when none did', () => {
    expect(Usage.mergeRate(3, 1)).toBe('Merged 3 of 4 finished tasks (75%)');
    expect(Usage.mergeRate(1, 0)).toBe('Merged 1 of 1 finished task (100%)');
    expect(Usage.mergeRate(0, 0)).toBeNull();
});

test('the summary names projects, providers and tasks as the user knows them, and says how tasks ended', () => {
    const summary = Usage.summary(
        history({
            total_usd: 4,
            projects: [
                { id: 'shop', cost_usd: 3 },
                { id: 'gone', cost_usd: 1 },
            ],
            providers: [{ id: 'claude_code', cost_usd: 4 }],
            models: [{ id: 'claude_code/', cost_usd: 4 }],
            tasks: [
                { id: 'a', title: 'Fix the cart', project_id: 'shop', cost_usd: 2, outcome: 'merged' },
                { id: 'b', title: '', project_id: 'shop', cost_usd: 1, outcome: null },
            ],
            merged: 1,
        }),
        { shop: 'Shop' },
        { claude_code: 'Claude Code' },
    );
    expect(summary.total).toBe('$4.00');
    expect(summary.projects.map((row) => [row.label, row.percent])).toEqual([
        ['Shop', 75],
        ['gone', 25],
    ]);
    expect(summary.models[0]?.label).toBe('Claude Code default');
    expect(summary.tasks.map((row) => [row.label, row.detail, row.percent])).toEqual([
        ['Fix the cart', 'Shop · Merged', 100],
        ['Untitled task', 'Shop', 50],
    ]);
    expect(summary.merges).toBe('Merged 1 of 1 finished task (100%)');
});

test('rated replies show by model how many were good and bad, with a bar for the good ones', () => {
    const ratings = [
        { id: 'claude_code/opus', good: 3, bad: 1 },
        { id: 'claude_code/', good: 0, bad: 2 },
    ];
    expect(Usage.summary(history({ ratings }), {}, { claude_code: 'Claude Code' }).ratings.map((row) => [row.label, row.cost, row.percent])).toEqual([
        ['opus', '3 good · 1 bad', 75],
        ['Claude Code default', '2 bad', 0],
    ]);
});

test('what the code map saved reads as tokens and dollars, and not at all when it saved nothing', () => {
    expect(Usage.savedText({ tokens: 1_234_000, cost_usd: 3.4 })).toBe('The code map saved about 1.2M tokens, about $3.40.');
    expect(Usage.savedText({ tokens: 48_000, cost_usd: 0.001 }), 'too little to price').toBe('The code map saved about 48k tokens.');
    expect(Usage.savedText({ tokens: 0, cost_usd: 0 })).toBeNull();
    expect(Usage.savedText(null)).toBeNull();
    expect(Usage.summary(history({ code_map: { tokens: 5000, cost_usd: 0 } }), {}, {}).saved).toBe('The code map saved about 5k tokens.');
});
