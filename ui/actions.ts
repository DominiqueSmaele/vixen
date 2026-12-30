// Project actions: the user's own commands, run in the open task's worktree. Their rows in the
// side panel, their output in the log drawer, and their editor in the project's settings.
// Uses app.ts's helpers and its log drawer, and the open task and projects agents.ts holds.

import * as Logic from './actions-logic.ts';
import { agentIcons, agentState, openAgent, renderSidePanel, takeSavedProject } from './agents.ts';
import * as Agents from './agents-logic.ts';
import { appendLog, call, escapeHtml, listen, openLogDrawer, showLogState, shownLog, state, toast } from './app.ts';
import { ContextMenu, type MenuEntry } from './context-menu.ts';
import type { ActionChanged } from './rust/ActionChanged.ts';
import type { ActionOutput } from './rust/ActionOutput.ts';
import type { ActionPrinted } from './rust/ActionPrinted.ts';
import type { ActionRun } from './rust/ActionRun.ts';
import type { AgentRemoved } from './rust/AgentRemoved.ts';
import type { AgentView } from './rust/AgentView.ts';
import type { ProjectAction } from './rust/ProjectAction.ts';
import type { ProjectSettingsView } from './rust/ProjectSettingsView.ts';
import type { Project } from './rust/Project.ts';
import { holderOf, keysFromPress, labelOf, problemWith, type Press } from './shortcuts-logic.ts';
import { currentShortcuts, recordKeys, stopRecording } from './shortcuts.ts';

const icons = {
    play: '<svg viewBox="0 0 24 24"><path d="M7 5v14l11-7Z"/></svg>',
    chevron: '<svg viewBox="0 0 24 24"><path d="m7 10 5 5 5-5"/></svg>',
    cross: '<svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6 6 18"/></svg>',
};

/** The latest run of each action, by task. */
const runsByTask: Record<string, ActionRun[]> = {};
/** How often each task's runs changed, to tell a list asked for before a change from one after. */
const changes: Record<string, number> = {};
/** The output in the log drawer: how many of its lines are shown, or what came while it's fetched. */
let shownOutput: { key: string; next: number | null; early: ActionPrinted[] } | null = null;
const once = Agents.oneAtATime();

/** The log drawer's key for an action's output in a task. */
const logKey = (agentId: string, actionId: string) => `action:${agentId}:${actionId}`;

/** The actions the task can run: its project's. A reviewer has no worktree of its own to run them in. */
function actionsFor(agent: AgentView | null): ProjectAction[] {
    if (!agent || agent.role === 'reviewer') return [];
    return agentState.projects.find((project) => project.id === agent.project_id)?.settings.actions ?? [];
}

/** What the side panel lists for the task. */
function listedFor(agent: AgentView): ProjectAction[] {
    return Logic.listedActions(actionsFor(agent), runsByTask[agent.id] ?? []);
}

/** The actions of the task on screen, for ⌘K and the list of shortcuts. */
function openTaskActions(): ProjectAction[] {
    return state.view === 'agents' ? actionsFor(openAgent()) : [];
}

function runOf(agentId: string, actionId: string): ActionRun | undefined {
    return runsByTask[agentId]?.find((run) => run.action_id === actionId);
}

/** Fetch the task's runs, again if one changed meanwhile. */
async function loadRuns(agentId: string): Promise<void> {
    const before = changes[agentId];
    const runs = await call<ActionRun[]>('action_runs', { id: agentId });
    if (changes[agentId] !== before) return loadRuns(agentId);
    runsByTask[agentId] = runs;
    if (openAgent()?.id === agentId) renderSidePanel();
}

/** Run an action in the task and show what it prints; one that runs already only shows. */
function runAction(agent: AgentView, action: ProjectAction): void {
    const start = async () => {
        if (!Logic.isRunning(runOf(agent.id, action.id))) await call<ActionRun>('run_action', { id: agent.id, actionId: action.id });
        await showOutput(agent.id, action.id);
    };
    // The toast says why it couldn't.
    once(logKey(agent.id, action.id), start).catch(() => {});
}

/** Run the open task's action called `actionId`, as ⌘K offers it. */
function runInOpenTask(actionId: string): void {
    const agent = openAgent();
    const action = actionsFor(agent).find((candidate) => candidate.id === actionId);
    if (agent && action) runAction(agent, action);
}

function stopAction(agentId: string, actionId: string): void {
    void call('stop_action', { id: agentId, actionId });
}

/** Open an action's output, which grows while it runs. */
async function showOutput(agentId: string, actionId: string): Promise<void> {
    const key = logKey(agentId, actionId);
    const opening: NonNullable<typeof shownOutput> = { key, next: null, early: [] };
    shownOutput = opening;
    const { run, lines, printed } = await call<ActionOutput>('action_output', { id: agentId, actionId });
    if (shownOutput !== opening) return;
    const title = agentState.agents.find((agent) => agent.id === agentId)?.title;
    openLogDrawer({ key, title: title ? `${run.name} · ${title}` : run.name, subtitle: '', lines, empty: 'Nothing printed yet.' });
    showRunState(agentId, runOf(agentId, actionId) ?? run);
    opening.next = printed;
    for (const early of opening.early) addLines(early);
}

function addLines(printed: ActionPrinted): void {
    if (shownOutput?.key !== logKey(printed.agent_id, printed.action_id)) return;
    if (shownOutput.next === null) {
        shownOutput.early.push(printed);
        return;
    }
    for (const line of Logic.unseenLines(shownOutput.next, printed)) appendLog({ id: shownOutput.key, line });
    shownOutput.next = Math.max(shownOutput.next, printed.from + printed.lines.length);
}

/** Say above the output how the run stands, with Stop while it goes on. */
function showRunState(agentId: string, run: ActionRun): void {
    const stop = run.state === 'running' ? () => stopAction(agentId, run.action_id) : null;
    showLogState(logKey(agentId, run.action_id), `${Logic.runLabel(run)} · $ ${run.command}`, stop);
}

// ---- Keys --------------------------------------------------------------------------------

/** The open task's action a key press starts, or null. */
function actionPressed(press: Press, inTerminal: boolean): ProjectAction | null {
    return Logic.actionForKeys(openTaskActions(), keysFromPress(press), inTerminal);
}

// ---- The side panel ----------------------------------------------------------------------

/** The project's actions in the side panel: one as a button, several as a menu. */
function actionsSectionHtml(agent: AgentView): string {
    const actions = listedFor(agent);
    if (!actions.length) return '';
    const more = 'data-panel-menu="actions" aria-haspopup="menu"';
    const chevron = `<span class="panel-chevron">${icons.chevron}</span>`;
    const value = (run: ActionRun | undefined) =>
        run ? `<span class="panel-value">${Logic.isRunning(run) ? '<span class="spinner"></span> ' : ''}${escapeHtml(Logic.runLabel(run))}</span>` : '';
    if (actions.length > 1) {
        const running = actions.map((action) => runOf(agent.id, action.id)).filter((run) => Logic.isRunning(run));
        return `
        <div class="panel-section">
            <button class="panel-row panel-menu-row" ${more}>${icons.play}<span>Actions</span>${value(running[0])}${chevron}</button>
        </div>`;
    }
    const [action] = actions;
    const run = runOf(agent.id, action.id);
    const keys = Logic.keysOfAction(action);
    return `
        <div class="panel-section">
            <div class="panel-split">
                <button class="panel-row" data-run-action="${escapeHtml(action.id)}" title="${escapeHtml(`${action.command}${keys ? ` (${keys})` : ''}`)}">${icons.play}<span>${escapeHtml(action.name)}</span>${value(run)}</button>
                ${run ? `<button class="panel-row panel-split-more" ${more} aria-label="More for this action" title="More for this action">${chevron}</button>` : ''}
            </div>
        </div>`;
}

/** What the actions' menu offers: each to run, then stopping and the output of those that ran. */
function actionMenuEntries(agent: AgentView): MenuEntry[] {
    const actions = listedFor(agent);
    const ran = actions.flatMap((action): MenuEntry[] => {
        const run = runOf(agent.id, action.id);
        if (!run) return [];
        return [
            { label: `Show Output of “${action.name}”`, icon: agentIcons.logs, run: () => showOutput(agent.id, action.id).catch(() => {}) },
            { label: `Stop “${action.name}”`, icon: agentIcons.stopSquare, hidden: run.state !== 'running', danger: true, run: () => stopAction(agent.id, action.id) },
        ];
    });
    return [
        ...actions.map((action) => ({
            label: action.name,
            icon: icons.play,
            shortcut: Logic.keysOfAction(action),
            disabled: Logic.isRunning(runOf(agent.id, action.id)),
            run: () => runAction(agent, action),
        })),
        ContextMenu.SEPARATOR,
        ...ran,
    ];
}

// ---- The editor in the project's settings --------------------------------------------------

/** The actions being edited, and the app's shortcuts the user agreed to give up for them. */
type Editor = { typed: () => ProjectAction[]; takenKeys: () => string[]; close: () => void };

/** Draw the editor of a project's actions in `box`. What's typed stays here until it's saved. */
function editActions(box: HTMLElement, actions: ProjectAction[]): Editor {
    const rows = actions.map((action) => ({ ...action }));
    const agreed = new Set<string>();
    let picking: { id: string; waiting: boolean; note: string; keys: string } | null = null;

    const rowHtml = (row: ProjectAction) => {
        const mine = picking?.id === row.id ? picking : null;
        const name = row.name.trim() || 'this action';
        return `
            <div class="action-row" data-action-row="${escapeHtml(row.id)}">
                <input class="input" data-action-field="name" value="${escapeHtml(row.name)}" placeholder="Run migrations" aria-label="Name" maxlength="60">
                <button type="button" class="shortcut-keys ${mine?.waiting ? 'waiting' : ''}" data-action-keys aria-label="${escapeHtml(`Shortcut for ${name}: ${row.shortcut || 'none'}. Change`)}">${mine?.waiting ? 'Press keys…' : escapeHtml(row.shortcut || 'Add shortcut')}</button>
                ${row.shortcut ? `<button type="button" class="link-button" data-action-clear aria-label="${escapeHtml(`Clear the shortcut for ${name}`)}">Clear</button>` : ''}
                <button type="button" class="icon-button" data-action-remove title="Remove" aria-label="${escapeHtml(`Remove ${name}`)}">${icons.cross}</button>
                <input class="input mono" data-action-field="command" value="${escapeHtml(row.command)}" placeholder="make migrate" aria-label="Command" spellcheck="false" autocapitalize="off" autocorrect="off">
                ${mine?.note ? `<span class="field-help" role="status">${escapeHtml(mine.note)}${mine.keys ? ' <button type="button" class="link-button" data-action-replace>Replace</button>' : ''}</span>` : ''}
            </div>`;
    };
    const render = (focus?: string) => {
        box.innerHTML = `${rows.map(rowHtml).join('')}<button type="button" class="button" data-action-add>Add Action</button>`;
        if (focus) box.querySelector<HTMLElement>(focus)?.focus();
    };
    const rowSelector = (id: string, inside: string) => `[data-action-row="${CSS.escape(id)}"] ${inside}`;
    const stop = () => {
        const id = picking?.id;
        stopRecording();
        picking = null;
        render(id && rowSelector(id, '[data-action-keys]'));
    };
    const give = (row: ProjectAction, keys: string) => {
        for (const other of rows) if (other.shortcut === keys) other.shortcut = '';
        row.shortcut = keys;
        stop();
    };
    const pick = (row: ProjectAction, keys: string) => {
        const problem = problemWith(keys, null);
        if (problem) {
            picking = { id: row.id, waiting: true, note: problem, keys: '' };
            render(rowSelector(row.id, '[data-action-keys]'));
            return;
        }
        const own = rows.find((other) => other !== row && other.shortcut === keys);
        const app = agreed.has(keys) ? null : holderOf(currentShortcuts(), keys, null);
        const holder = own ? own.name.trim() || 'another action' : app && labelOf(app);
        if (!holder) {
            give(row, keys);
            return;
        }
        stopRecording();
        picking = { id: row.id, waiting: false, note: `${keys} is used by “${holder}”.`, keys };
        render(rowSelector(row.id, '[data-action-replace]'));
    };

    box.addEventListener('input', (event) => {
        if (!(event.target instanceof HTMLInputElement)) return;
        const field = event.target.dataset.actionField;
        const id = event.target.closest<HTMLElement>('[data-action-row]')?.dataset.actionRow;
        const row = rows.find((candidate) => candidate.id === id);
        if (row && (field === 'name' || field === 'command')) row[field] = event.target.value;
    });
    box.addEventListener('click', (event) => {
        const button = event.target instanceof Element ? event.target.closest<HTMLElement>('button') : null;
        if (!button) return;
        if (button.dataset.actionAdd !== undefined) {
            stopRecording();
            picking = null;
            const id = crypto.randomUUID();
            rows.push({ id, name: '', command: '', shortcut: '' });
            render(rowSelector(id, '[data-action-field="name"]'));
            return;
        }
        const row = rows.find((candidate) => candidate.id === button.closest<HTMLElement>('[data-action-row]')?.dataset.actionRow);
        if (!row) return;
        const { actionKeys, actionClear, actionRemove, actionReplace } = button.dataset;
        if (actionKeys !== undefined) {
            if (picking?.waiting && picking.id === row.id) {
                stop();
                return;
            }
            picking = { id: row.id, waiting: true, note: '', keys: '' };
            recordKeys((keys) => pick(row, keys), stop);
            render(rowSelector(row.id, '[data-action-keys]'));
        } else if (actionReplace !== undefined && picking?.keys) {
            agreed.add(picking.keys);
            give(row, picking.keys);
        } else if (actionClear !== undefined) {
            row.shortcut = '';
            stopRecording();
            picking = null;
            render(rowSelector(row.id, '[data-action-keys]'));
        } else if (actionRemove !== undefined) {
            rows.splice(rows.indexOf(row), 1);
            stopRecording();
            picking = null;
            render('[data-action-add]');
        }
    });
    render();
    return {
        typed: () => Logic.typedActions(rows),
        takenKeys: () => rows.map((row) => row.shortcut).filter((keys) => agreed.has(keys)),
        close: stopRecording,
    };
}

/** Take `keys` from every project's actions, for an app shortcut the user gave them to. */
async function clearActionKeys(keys: string): Promise<void> {
    for (const { project } of Logic.holdersOf(agentState.projects, keys)) {
        // Read again, so nothing changed since is written over.
        const { settings } = await call<ProjectSettingsView>('project_settings', { projectId: project.id });
        const actions = (settings.actions ?? []).map((action) => (action.shortcut === keys ? { ...action, shortcut: '' } : action));
        takeSavedProject(await call<Project>('save_project_settings', { projectId: project.id, settings: { ...settings, actions } }));
    }
}

async function initActions(): Promise<void> {
    await listen<ActionPrinted>('action-printed', ({ payload }) => addLines(payload));
    await listen<ActionChanged>('action-changed', ({ payload: { agent_id: agentId, run } }) => {
        changes[agentId] = (changes[agentId] ?? 0) + 1;
        runsByTask[agentId] = Logic.withRun(runsByTask[agentId] ?? [], run);
        if (openAgent()?.id === agentId) renderSidePanel();
        showRunState(agentId, run);
        const notice = Logic.endedNotice(run);
        if (notice && shownLog() !== logKey(agentId, run.action_id)) toast(notice);
    });
    await listen<AgentRemoved>('agent-removed', ({ payload }) => {
        delete runsByTask[payload.id];
        delete changes[payload.id];
    });
}

export { actionMenuEntries, actionPressed, actionsSectionHtml, clearActionKeys, editActions, initActions, listedFor, loadRuns, openTaskActions, runAction, runInOpenTask };
