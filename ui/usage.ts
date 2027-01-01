// The usage history: a dialog with what agents spent over a stretch of days, by day, project,
// provider, model and task, and how often tasks were merged.

import { $, call, escapeHtml, showDialog, spendingNames } from './app.ts';
import type { History } from './rust/History.ts';
import { selectMenuHtml } from './select-menu.ts';
import { type Row, type Summary, Usage } from './usage-logic.ts';

/** The stretch shown last, kept while Vixen runs. */
let shownDays = 30;

/** Tasks the history shows before the rest are asked for, so the dialog stays short. */
const TASKS_SHOWN = 5;

/**
 * A breakdown under its title, with a closing line when there is one. Nothing when it's empty.
 * Rows past the first `shown` wait behind a button.
 */
function rowsHtml(title: string, rows: Row[], last: string | null = null, shown = rows.length): string {
    if (!rows.length && !last) return '';
    // One row is all of it: a full bar would say nothing.
    const bar = (row: Row) => (rows.length > 1 ? `<div class="usage-bar"><span style="width:${row.percent}%"></span></div>` : '');
    const closing = last ? `<div class="usage-before-tasks">${escapeHtml(last)}</div>` : '';
    const list = (some: Row[]) =>
        some
            .map(
                (row) => `
            <div class="spending-row">
                <span class="spending-name" title="${escapeHtml(row.label)}">${escapeHtml(row.label)}${row.detail ? ` <span class="spending-detail">${escapeHtml(row.detail)}</span>` : ''}</span>
                <span class="spending-cost">${escapeHtml(row.cost)}</span>
                ${bar(row)}
            </div>`,
            )
            .join('');
    const more = rows.length - shown;
    const rest =
        more > 0
            ? `<div class="usage-rest" id="usage-rest" hidden>${list(rows.slice(shown))}</div>
               <button type="button" class="link-button usage-show-rest" aria-expanded="false" aria-controls="usage-rest" data-more="${more}">Show ${more} more</button>`
            : '';
    return `<div class="spending-group"><div class="usage-group-title">${escapeHtml(title)}</div>${list(rows.slice(0, shown))}${rest}${closing}</div>`;
}

/** Show the rows that wait behind `button`, or put them away again. */
function toggleRest(button: HTMLElement): void {
    const rest = $('#usage-rest');
    if (!rest) return;
    rest.hidden = !rest.hidden;
    button.setAttribute('aria-expanded', String(!rest.hidden));
    button.textContent = rest.hidden ? `Show ${button.dataset.more} more` : 'Show fewer';
}

function historyHtml(summary: Summary): string {
    const bars = summary.bars
        .map(
            (bar) =>
                `<span class="usage-chart-bar" title="${escapeHtml(`${bar.label}: ${bar.cost}`)}"><span style="height:${Math.max(bar.percent, bar.percent > 0 ? 3 : 0)}%"></span></span>`,
        )
        .join('');
    const first = summary.bars[0]?.label ?? '';
    const last = summary.bars.at(-1)?.label ?? '';
    return `
        <div class="usage-history-head">
            <span><span class="usage-history-total" id="usage-history-total">${escapeHtml(summary.total)}</span>${summary.countedSince ? ` <span class="usage-history-since" id="usage-history-since">${escapeHtml(summary.countedSince)}</span>` : ''}</span>
            ${summary.merges ? `<span class="usage-history-merges">${escapeHtml(summary.merges)}</span>` : ''}
        </div>
        <div class="usage-chart" id="usage-chart">${bars}</div>
        <div class="usage-chart-axis"><span>${escapeHtml(first)}</span><span>${escapeHtml(last)}</span></div>
        <div class="usage-history-columns">
            <div>${rowsHtml('Costliest tasks', summary.tasks, summary.beforeTasks, TASKS_SHOWN)}</div>
            <div>${rowsHtml('By project', summary.projects)}${rowsHtml('By provider', summary.providers)}${rowsHtml('By model', summary.models)}${rowsHtml('Rated replies', summary.ratings)}</div>
        </div>
        <div class="usage-history-foot">
        ${summary.saved ? `<div class="usage-saved" id="usage-history-saved" title="Files agents didn’t read because a code map lookup told them enough.">${escapeHtml(summary.saved)}</div>` : ''}
        <div class="usage-note">Claude plans show API prices. Codex and Gemini don’t report spending.</div>
        </div>`;
}

/** Counts the asks for the history, so only the newest answer shows. */
let historyAsked = 0;

async function renderHistory(): Promise<void> {
    if (!$('#usage-history')) return;
    const asked = ++historyAsked;
    const history = await call<History>('usage_history', { days: shownDays });
    const { projects, providers } = spendingNames();
    // Asked again while this one loaded, even for the same days: that answer is the one to show.
    const box = $('#usage-history');
    if (asked !== historyAsked || !box) return;
    box.innerHTML = historyHtml(Usage.summary(history, projects, providers));
}

/** Open the usage history on the stretch of days shown last. */
async function openUsageHistory(): Promise<void> {
    const range = selectMenuHtml({
        id: 'usage-range',
        name: 'Days shown',
        value: String(shownDays),
        options: Usage.RANGES.map((choice) => ({ value: String(choice.days), label: choice.label })),
        className: 'usage-range',
    });
    const closed = showDialog({
        title: 'Usage history',
        wide: true,
        body: `${range}<div class="usage-history" id="usage-history"></div>`,
        actions: [{ label: 'Close', value: null }],
    });
    const picked = $<HTMLInputElement>('#usage-range');
    picked?.addEventListener('change', () => {
        shownDays = Number(picked.value);
        void renderHistory().catch(() => {});
    });
    $('#usage-history')?.addEventListener('click', (event) => {
        const button = event.target instanceof Element ? event.target.closest<HTMLElement>('.usage-show-rest') : null;
        if (button) toggleRest(button);
    });
    await renderHistory().catch(() => {});
    await closed;
}

export { openUsageHistory };
