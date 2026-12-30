// The bar above a task that says where its branch stands, with the one next step on the right and
// every other way to finish in its menu. Uses call, invoke, closest, escapeHtml and toast from app.ts.

import { agentIcons, finishSituation, mergePullRequest, openAgent } from './agents.ts';
import { $, closest, escapeHtml, invoke } from './app.ts';
import * as Agents from './agents-logic.ts';
import * as Logic from './finish-logic.ts';
import { isAskingToFix, isRefreshing } from './pull-request.ts';
import type { BranchState } from './rust/BranchState.ts';

/** How often the open task's branch is looked at while the window shows: it may change outside Vixen. */
const LOOK_EVERY_MS = 10_000;
/** How long a look counts, a few missed ones included. */
const LOOK_COUNTS_MS = 45_000;

/** What the last look at each task's branch found; null when it failed. */
const found = new Map<string, { state: BranchState | null; at: number }>();
/** The number of the look that counts for each task: an earlier one's answer is dropped. */
const counts = new Map<string, number>();
const underWay = new Map<string, number>();
let looks = 0;

/** Where a task's branch stands, unless that isn't known or was too long ago. */
export function branchOf(id: string): BranchState | null {
    const last = found.get(id);
    return last && Date.now() - last.at < LOOK_COUNTS_MS ? last.state : null;
}

export function isUnreadable(id: string): boolean {
    return found.get(id)?.state === null;
}

/** The branch changed or is about to: what's known of it, and what's being read now, no longer counts. */
export function forgetBranch(id: string): void {
    found.delete(id);
    counts.set(id, ++looks);
}

/** Look at a task's branch again, and draw the bar with what's found. */
export async function lookAtBranch(id: string): Promise<void> {
    const look = ++looks;
    counts.set(id, look);
    underWay.set(id, look);
    // Quietly: the bar itself says when it can't be read.
    const state = await invoke<BranchState>('branch_state', { id }).catch(() => null);
    if (underWay.get(id) === look) underWay.delete(id);
    if (counts.get(id) !== look) return;
    found.set(id, { state, at: Date.now() });
    renderFinishBar();
}

/** Look at the open task's branch, when it may have changed and nothing looks yet. */
function lookAtOpenTask(): void {
    const agent = openAgent();
    if (document.visibilityState !== 'visible' || !agent || !$('#finish-bar')) return;
    if (Agents.canFinish(agent) && agent.role !== 'reviewer' && !underWay.has(agent.id)) void lookAtBranch(agent.id);
    // What's known may have become too old meanwhile.
    renderFinishBar();
}

let drawn = { element: null as Element | null, html: '' };

/** Draw the bar of the open task, only when it changed: a click on it under way isn't lost. */
export function renderFinishBar(): void {
    const element = $('#finish-bar');
    const agent = openAgent();
    if (!element || !agent) return;
    const situation = finishSituation(agent);
    const bar = Logic.barFor(situation);
    const html = bar ? barHtml(bar, agent.id, agent.pull_request ?? '', situation.branch?.head ?? '') : '';
    if (drawn.element === element && drawn.html === html) return;
    drawn = { element, html };
    element.innerHTML = html;
}

function barHtml(bar: Logic.Bar, id: string, url: string, head: string): string {
    const chip = bar.chip
        ? `<a class="finish-chip" href="#" data-href="${escapeHtml(url)}" title="Open the pull request on GitHub">${agentIcons.pullRequest}${escapeHtml(bar.chip)}</a>`
        : `<span class="finish-icon" aria-hidden="true">${agentIcons.branch}</span>`;
    return `
        <div class="finish-bar finish-${bar.tint}" data-state="${bar.state}" role="group" aria-label="Finish this task">
            ${chip}
            <div class="finish-text" aria-live="polite">
                <span class="finish-title">${bar.spinner ? '<span class="spinner"></span> ' : ''}${escapeHtml(bar.title)}</span>
                <span class="finish-line" title="${escapeHtml(bar.line)}">${escapeHtml(bar.line)}</span>
            </div>
            <div class="finish-actions">
                ${bar.button ? buttonHtml(bar.button, id, url, head) : ''}
                <button type="button" class="button finish-more" data-panel-menu="finish" ${bar.state === 'busy' ? 'disabled' : ''} aria-haspopup="menu" aria-label="More ways to finish" title="More ways to finish">${agentIcons.chevron}</button>
            </div>
        </div>`;
}

function buttonHtml({ label, action, waits }: NonNullable<Logic.Bar['button']>, id: string, url: string, head: string): string {
    // The commit that's shown goes with the button: that one is merged, or nothing is.
    const does: Partial<Record<Logic.Action, string>> = {
        'merge-pull-request': `data-merge-head="${escapeHtml(head)}"`,
        'fix-conflicts': 'data-pull-request="fix" data-problem="conflicts"',
        'fix-checks': 'data-pull-request="fix" data-problem="checks"',
        refresh: 'data-pull-request="refresh"',
        open: `data-open-url="${escapeHtml(url)}"`,
    };
    const asking = (action.startsWith('fix-') && isAskingToFix(id)) || (action === 'refresh' && isRefreshing(id));
    const disabled = !!waits || asking;
    // The arrow beside it takes the same look, and always works: a button that waits is a plain one.
    const primary = disabled || action === 'open' || action === 'refresh' ? '' : 'button-primary';
    return `<button type="button" class="button ${primary}" ${does[action] ?? `data-action="${action}"`} ${disabled ? 'disabled' : ''} title="${escapeHtml(waits)}">${escapeHtml(label)}</button>`;
}

export function initFinishBar(): void {
    document.addEventListener('click', (event) => {
        const button = closest(event, '#finish-bar [data-merge-head], #finish-bar [data-open-url]');
        if (!button) return;
        const { mergeHead, openUrl } = button.dataset;
        if (openUrl) invoke('open_url', { url: openUrl }).catch(() => {});
        else if (mergeHead) mergePullRequest(mergeHead).catch(() => {});
    });
    setInterval(lookAtOpenTask, LOOK_EVERY_MS);
    window.addEventListener('focus', lookAtOpenTask);
    document.addEventListener('visibilitychange', lookAtOpenTask);
}
