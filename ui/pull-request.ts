// A task's pull request: its section in the side panel, with the buttons that have the agent fix
// it, and its sign in the sidebar. Uses call, closest and escapeHtml from app.ts.

import { agentIcons, openAgent, renderSidePanel } from './agents.ts';
import * as Agents from './agents-logic.ts';
import { call, closest, escapeHtml } from './app.ts';
import * as Logic from './pull-request-logic.ts';
import type { AgentView } from './rust/AgentView.ts';
import type { CheckOutcome } from './rust/CheckOutcome.ts';
import type { PullRequestCheck } from './rust/PullRequestCheck.ts';

/** Tasks whose list of checks is open; closed, only what failed is listed. */
const checksOpen = new Set<string>();
const once = Agents.oneAtATime();
const refreshKey = (id: string) => `refresh:${id}`;
const fixKey = (id: string) => `fix:${id}`;

/** Whether the agent is being asked to fix the task's pull request right now. */
export const isAskingToFix = (id: string): boolean => once.has(fixKey(id));
/** Whether GitHub is being asked about it right now. */
export const isRefreshing = (id: string): boolean => once.has(refreshKey(id));

/** The section of the side panel on the task's pull request. `free` says that nothing works on the task. */
export function pullRequestHtml(agent: AgentView, free: boolean): string {
    if (!agent.pull_request) return '';
    const merged = agent.pull_request_watch.state === 'MERGED';
    return `
        <div class="panel-section" id="pull-request-panel">
            <a class="panel-row" href="#" data-href="${escapeHtml(agent.pull_request)}" title="${escapeHtml(agent.pull_request)}">${agentIcons.pullRequest}<span>Pull request</span><span class="panel-value">${escapeHtml(Logic.label(agent))}</span></a>
            ${lineHtml(Logic.conflictLine(agent), agentIcons.merge)}
            ${checksHtml(agent)}
            ${lineHtml(Logic.reviewLine(agent), agentIcons.chat)}
            ${fixesHtml(agent, free)}
            ${merged ? '' : checkedHtml(agent)}
        </div>`;
}

/** The tone of an icon, as its class. */
const toneClass = (tone: Logic.Tone) => `pr-${tone}`;

function lineHtml(line: { text: string; tone: Logic.Tone } | null, icon: string): string {
    return line ? `<div class="panel-row static ${toneClass(line.tone)}" title="${escapeHtml(line.text)}">${icon}<span>${escapeHtml(line.text)}</span></div>` : '';
}

function checksHtml(agent: AgentView): string {
    const status = Logic.statusOf(agent);
    const summary = status && Logic.checksSummary(status);
    if (!summary) return '';
    const open = checksOpen.has(agent.id);
    const listed = open ? status.checks : status.checks.filter((check) => check.outcome === 'failed');
    return `
            <button type="button" class="panel-row ${toneClass(summary.tone)}" data-pull-request="checks" aria-expanded="${open}" title="${escapeHtml(`Checks: ${summary.text}`)}">
                ${summary.tone === 'good' ? agentIcons.checkCircle : summary.tone === 'bad' ? agentIcons.alert : agentIcons.clock}<span>Checks</span><span class="panel-value">${summary.groups.map(countHtml).join('')}</span>
            </button>
            ${listed.map(checkHtml).join('')}`;
}

/** How a check's outcome looks. */
function outcomeLook(outcome: CheckOutcome): { icon: string; tone: string } {
    const looks: Record<CheckOutcome, { icon: string; tone: Logic.Tone }> = {
        passed: { icon: agentIcons.check, tone: 'good' },
        failed: { icon: agentIcons.cross, tone: 'bad' },
        running: { icon: agentIcons.clock, tone: 'muted' },
        cancelled: { icon: agentIcons.cross, tone: 'muted' },
    };
    return { icon: looks[outcome].icon, tone: toneClass(looks[outcome].tone) };
}

/** How many checks stand this way: an icon and a number, as words don't fit the panel. */
function countHtml({ outcome, checks }: { outcome: CheckOutcome; checks: number }): string {
    const { icon, tone } = outcomeLook(outcome);
    return `<span class="pr-count ${tone}" aria-label="${checks} ${outcome}">${icon}${checks}</span>`;
}

function checkHtml(check: PullRequestCheck): string {
    const { icon, tone } = outcomeLook(check.outcome);
    const row = `${icon}<span>${escapeHtml(check.name)}</span>`;
    const look = `class="panel-row pr-check ${tone}" title="${escapeHtml(`${check.name}: ${check.outcome}`)}"`;
    return check.url ? `<a ${look} href="#" data-href="${escapeHtml(check.url)}">${row}</a>` : `<div ${look}>${row}</div>`;
}

function fixesHtml(agent: AgentView, free: boolean): string {
    const asking = once.has(fixKey(agent.id));
    const buttons = Logic.fixes(agent, free).map(
        ({ problem, label, waits }) =>
            `<button type="button" class="button" data-pull-request="fix" data-problem="${problem}" ${asking || waits ? 'disabled' : ''} title="${escapeHtml(waits || 'The agent fixes it and pushes')}">${label}</button>`,
    );
    return buttons.length ? `<div class="pr-fixes">${buttons.join('')}</div>` : '';
}

/** When GitHub was asked last; clicking asks again. */
function checkedHtml(agent: AgentView): string {
    const looking = once.has(refreshKey(agent.id));
    const line = Logic.checkedLine(agent);
    return `
            <button type="button" class="panel-row pr-checked ${line.old ? 'warning-row' : ''}" data-pull-request="refresh" ${looking ? 'disabled' : ''} title="${escapeHtml(line.title)}">
                ${looking ? '<span class="spinner"></span>' : agentIcons.refresh}<span>${escapeHtml(looking ? 'Checking…' : line.text)}</span>
            </button>`;
}

/** The sign of a task's open pull request, for its card in the sidebar. */
export function pullRequestSign(agent: AgentView): string {
    const sign = Logic.sign(agent);
    return sign ? `<span class="pr-sign ${toneClass(sign.tone)}" title="${escapeHtml(sign.title)}">${agentIcons.pullRequest}</span>` : '';
}

/** Do `action` for the task, once at a time, with the panel showing that it's under way. */
async function during(key: string, action: () => Promise<unknown>): Promise<void> {
    const done = once(key, async () => {
        await action();
    });
    renderSidePanel();
    // The toast says why it couldn't.
    await done.catch(() => {});
    renderSidePanel();
}

export function initPullRequests(): void {
    document.addEventListener('click', (event) => {
        const button = closest(event, '[data-pull-request]');
        const agent = openAgent();
        if (!button || !agent) return;
        const { id } = agent;
        if (button.dataset.pullRequest === 'checks') {
            if (!checksOpen.delete(id)) checksOpen.add(id);
            renderSidePanel();
        } else if (button.dataset.pullRequest === 'refresh') {
            void during(refreshKey(id), () => call('refresh_pull_request', { id }));
        } else {
            void during(fixKey(id), () => call('fix_pull_request', { id, problem: button.dataset.problem }));
        }
    });
}
