// The usage history: what was spent over a stretch of days, by day, project, provider, model
// and task, and how often tasks were merged. No DOM here.

import { formatCost, formatTokens } from './agents-logic.ts';
import type { CodeMapSaved } from './rust/CodeMapSaved.ts';
import type { History } from './rust/History.ts';
import type { ModelRating } from './rust/ModelRating.ts';
import type { Share } from './rust/Share.ts';

/** The stretches of days the history can show. */
const RANGES = [
    { days: 7, label: 'Last 7 days' },
    { days: 30, label: 'Last 30 days' },
    { days: 90, label: 'Last 90 days' },
    { days: 365, label: 'Last year' },
];

/** Past this many days, the chart shows a bar per week rather than per day. */
const DAILY_BARS = 90;

/** A bar of the chart: its day (or a week's first day), what it cost and its height in percent of the highest. */
type Bar = { day: string; label: string; cost: string; percent: number };

/** One line of a breakdown: who spent it, how much, and its share of the whole. */
type Row = { id: string; label: string; detail: string; cost: string; percent: number };

type Summary = {
    total: string;
    bars: Bar[];
    projects: Row[];
    providers: Row[];
    models: Row[];
    tasks: Row[];
    /** What was spent before tasks were counted, under the tasks, or null when nothing was. */
    beforeTasks: string | null;
    /** When counting began, if that's later than the stretch shown starts, or null. */
    countedSince: string | null;
    /** How often finished tasks were merged, or null when none finished. */
    merges: string | null;
    /** How the user rated each model's replies: the bar is the share of good ones. */
    ratings: Row[];
    /** What the code map saved, or null when it saved nothing. */
    saved: string | null;
};

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/** `2026-12-18` as "18 Dec". */
function dayLabel(day: string): string {
    const [, month, date] = day.split('-').map(Number);
    return `${date ?? ''} ${MONTHS[(month ?? 1) - 1] ?? ''}`.trim();
}

/** A day for each bar, or a week for each once there are too many days to draw. */
function bars(history: History): Bar[] {
    const weekly = history.days.length > DAILY_BARS;
    const grouped: { day: string; cost: number; days: number }[] = [];
    history.days.forEach((day, index) => {
        // Weeks count back from today, so the newest bar is a whole week and only the oldest may be short.
        if (!weekly || index === 0 || (history.days.length - index) % 7 === 0) grouped.push({ day: day.day, cost: 0, days: 0 });
        const last = grouped.at(-1);
        if (last) {
            last.cost += day.cost_usd;
            last.days += 1;
        }
    });
    const highest = Math.max(...grouped.map((bar) => bar.cost), 0);
    return grouped.map((bar) => ({
        day: bar.day,
        // Only a whole week is one: the oldest bar may hold a few days, or one.
        label: bar.days === 7 ? `Week of ${dayLabel(bar.day)}` : bar.days > 1 ? `${bar.days} days from ${dayLabel(bar.day)}` : dayLabel(bar.day),
        cost: formatCost(bar.cost),
        percent: highest > 0 ? Math.round((bar.cost / highest) * 100) : 0,
    }));
}

/** A model's name, or its provider's default: ids are `provider/model`. */
function modelLabel(id: string, providers: Record<string, string>): string {
    const slash = id.indexOf('/');
    const provider = slash < 0 ? id : id.slice(0, slash);
    const model = slash < 0 ? '' : id.slice(slash + 1);
    return model || `${providers[provider] ?? provider} default`;
}

/** "3 good · 1 bad", without the part that is none. */
function ratingText(rating: ModelRating): string {
    return [rating.good ? `${rating.good} good` : '', rating.bad ? `${rating.bad} bad` : ''].filter(Boolean).join(' · ');
}

/** "Merged 3 of 4 finished tasks (75%)", or null when none finished. */
function mergeRate(merged: number, discarded: number): string | null {
    const finished = merged + discarded;
    if (!finished) return null;
    return `Merged ${merged} of ${finished} finished ${finished === 1 ? 'task' : 'tasks'} (${Math.round((merged / finished) * 100)}%)`;
}

/** "The code map saved about 1.2M tokens, about $3.40.", or null when it saved nothing. */
function savedText(saved: CodeMapSaved | null | undefined): string | null {
    if (!saved || saved.tokens <= 0) return null;
    const cost = saved.cost_usd >= 0.01 ? `, about ${formatCost(saved.cost_usd)}` : '';
    return `The code map saved about ${formatTokens(saved.tokens)} tokens${cost}.`;
}

/** "Counted since 18 Dec" when Vixen began recording after the stretch shown starts, or null. */
function countedSince(history: History): string | null {
    const first = history.days[0]?.day;
    return first && first > history.since ? `Counted since ${dayLabel(first)}` : null;
}

/**
 * The history as the dialog shows it, named as the user knows things. A project or provider
 * that's gone keeps its line, by its id.
 */
function summary(history: History, projects: Record<string, string>, providers: Record<string, string>): Summary {
    const share = (cost: number) => (history.total_usd > 0 ? Math.round((cost / history.total_usd) * 100) : 0);
    const rows = (shares: Share[], name: (id: string) => string) =>
        shares.map((item) => ({ id: item.id, label: name(item.id), detail: '', cost: formatCost(item.cost_usd), percent: share(item.cost_usd) }));
    const highest = Math.max(...history.tasks.map((task) => task.cost_usd), 0);
    return {
        total: formatCost(history.total_usd),
        bars: bars(history),
        projects: rows(history.projects, (id) => projects[id] ?? id),
        providers: rows(history.providers, (id) => providers[id] ?? id),
        models: rows(history.models, (id) => modelLabel(id, providers)),
        tasks: history.tasks.map((task) => ({
            id: task.id,
            label: task.title || 'Untitled task',
            detail: [projects[task.project_id] ?? task.project_id, task.outcome === 'merged' ? 'Merged' : task.outcome === 'discarded' ? 'Discarded' : '']
                .filter(Boolean)
                .join(' · '),
            cost: formatCost(task.cost_usd),
            percent: highest > 0 ? Math.round((task.cost_usd / highest) * 100) : 0,
        })),
        // Under a cent is rounding left over from the tasks that do count it.
        beforeTasks: history.before_tasks_usd >= 0.01 ? `${formatCost(history.before_tasks_usd)} more from before tasks were counted` : null,
        countedSince: countedSince(history),
        merges: mergeRate(history.merged, history.discarded),
        ratings: history.ratings.map((rating) => ({
            id: rating.id,
            label: modelLabel(rating.id, providers),
            detail: '',
            cost: ratingText(rating),
            percent: Math.round((rating.good / Math.max(rating.good + rating.bad, 1)) * 100),
        })),
        saved: savedText(history.code_map),
    };
}

export type { Bar, Row, Summary };
export const Usage = { RANGES, bars, countedSince, dayLabel, mergeRate, modelLabel, savedText, summary };
