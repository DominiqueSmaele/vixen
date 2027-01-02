// Projects' own apps, in Settings: switch on, off and open the one in each project's checkout,
// whatever it's written in.

import { agentState, editProjectApp, projectBadgeHtml } from './agents.ts';
import { $, call, closest, copyText, escapeHtml, listen, need, openLogDrawer, showDialog, state, toast } from './app.ts';
import { ContextMenu, type MenuEntry } from './context-menu.ts';
import * as Logic from './project-apps-logic.ts';
import type { ProjectApp } from './rust/ProjectApp.ts';
import { PORT_PROBLEM, parsePort } from './settings-logic.ts';
import { rowHtml, sectionHtml } from './settings.ts';

const view: { apps: ProjectApp[] } = { apps: [] };

const MORE = '<svg viewBox="0 0 24 24"><circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/></svg>';

function appOf(id: string | undefined): ProjectApp | undefined {
    return view.apps.find((app) => app.project_id === id);
}

// ---- The rows ---------------------------------------------------------------

/** What an app's row in Settings is known by. */
const KEY = 'app:';

/** A project's app as a setting: how it stands and where, its menu and its switch. */
function appRowHtml(app: ProjectApp): string {
    const id = escapeHtml(app.project_id);
    const project = agentState.projects.find((candidate) => candidate.id === app.project_id);
    const { label, tone } = Logic.appStatus(app);
    const address = app.url
        ? `<button type="button" class="link-button" data-app-open="${id}" ${app.state === 'running' ? `title="Open ${escapeHtml(app.url)}"` : 'disabled'}>${escapeHtml(Logic.shownAddress(app.url))}</button>`
        : '';
    const help = `
        <span class="app-state" data-unsearched><span class="status-text ${tone}"><span class="dot"></span>${label}</span>${address}</span>
        ${app.error && app.command ? `<span class="app-error" data-unsearched>${escapeHtml(app.error)}</span>` : ''}`;
    const control = `
        ${app.command ? '' : `<button type="button" class="button button-ghost" data-app-command="${id}">Set Dev Command</button>`}
        <button type="button" class="icon-button" data-app-menu="${id}" aria-haspopup="menu" title="More">${MORE}</button>
        ${app.command ? `<button type="button" class="switch ${app.on ? 'on' : ''} ${app.state === 'starting' && !app.error ? 'busy' : ''}" data-app-toggle="${id}" role="switch" aria-checked="${app.on}" aria-label="${escapeHtml(app.name)}" title="${app.on ? 'Switch off' : 'Keep it running'}"></button>` : ''}`;
    const name = `<span class="app-name">${project ? projectBadgeHtml(project) : ''}<span>${escapeHtml(app.name)}</span></span>`;
    return rowHtml(name, help, control, { className: 'app-row', key: `${KEY}${app.project_id}`, words: 'project app server dev command port run start' });
}

function projectAppsSectionHtml(): string {
    const rows = view.apps.map(appRowHtml).join('') || '<div class="settings-empty">No projects yet. Add one from the sidebar.</div>';
    return sectionHtml('Your projects', rows, 'settings-project-apps', 'The app in each project’s own folder. One that’s on runs whenever Vixen does.');
}

/** Draw them again where they show, and leave the keyboard where it was. */
function render(): void {
    const section = $('#settings-project-apps');
    if (!section) return;
    const focused = section.contains(document.activeElement) && document.activeElement instanceof HTMLElement ? document.activeElement.dataset : {};
    section.outerHTML = projectAppsSectionHtml();
    const key = Object.entries(focused)[0];
    if (key) [...document.querySelectorAll<HTMLElement>('#settings-project-apps button')].find((button) => button.dataset[key[0]] === key[1])?.focus();
}

/** Which read of the apps is the newest: an older one that answers later is passed over. */
let newest = 0;

async function refreshProjectApps(): Promise<void> {
    const mine = ++newest;
    const apps = await call<ProjectApp[]>('project_apps').catch(() => null);
    if (!apps || mine !== newest) return;
    view.apps = apps;
    render();
}

// ---- What they do -----------------------------------------------------------

async function toggle(app: ProjectApp): Promise<void> {
    // call() and the row both say why one couldn't start.
    const id = app.project_id;
    await (app.on ? call('stop_project_app', { id }) : call('start_project_app', { id })).catch(() => {});
}

async function openLogs(app: ProjectApp): Promise<void> {
    const lines = await call<string[]>('project_app_logs', { id: app.project_id });
    openLogDrawer({ key: Logic.logKey(app.project_id), title: `${app.name} · app`, subtitle: app.command ? `$ ${app.command}` : '', lines, empty: 'Nothing logged yet.' });
}

async function changePort(app: ProjectApp): Promise<void> {
    const result = await showDialog({
        title: `${app.name} port`,
        body: 'Its dev command gets it as <code>$PORT</code>.',
        input: { type: 'number', min: '1024', max: '65535', value: String(app.port ?? '') },
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Save', value: 'save', className: 'button-primary' },
        ],
    });
    if (!result) return;
    const port = parsePort(result.value);
    if (port === null) return toast(PORT_PROBLEM, 'error');
    await call('set_project_app_port', { id: app.project_id, port }).catch(() => {});
}

/** Start an app again, such as after a change to its settings. */
async function restart(app: ProjectApp): Promise<void> {
    const id = app.project_id;
    await call('stop_project_app', { id });
    await call('start_project_app', { id });
}

function menuOf(app: ProjectApp): MenuEntry[] {
    const id = app.project_id;
    return [
        { label: app.on ? 'Switch Off' : 'Switch On', hidden: !app.command, run: () => toggle(app) },
        { label: 'Restart', hidden: !app.on, run: () => restart(app).catch(() => {}) },
        ContextMenu.SEPARATOR,
        { label: 'Open in Browser', hidden: !app.url, disabled: app.state !== 'running', run: () => call('open_url', { url: app.url }) },
        { label: 'Copy Address', hidden: !app.url, run: () => copyText(app.url ?? '') },
        { label: 'Show Log', hidden: !app.command, run: () => openLogs(app) },
        ContextMenu.SEPARATOR,
        { label: app.port ? `Change Port ${app.port}…` : 'Choose Port…', disabled: app.state !== 'stopped', run: () => changePort(app) },
        { label: 'Dev Command…', run: () => editProjectApp(id) },
    ];
}

function bindEvents(): void {
    need('#settings').addEventListener('click', (event) => {
        const button = closest(event, 'button');
        const data = button?.dataset;
        if (!button || !data) return;
        const app = appOf(data.appToggle ?? data.appOpen ?? data.appMenu ?? data.appCommand);
        if (!app) return;
        if (data.appToggle) void toggle(app);
        if (data.appOpen) void call('open_url', { url: app.url });
        if (data.appCommand) void editProjectApp(app.project_id);
        if (data.appMenu) ContextMenu.openUnder(button.getBoundingClientRect(), menuOf(app));
    });
    window.addEventListener('vixen:view-changed', () => {
        // A command guessed from the project's files may be another by now.
        if (state.view === 'settings') void refreshProjectApps();
    });
}

ContextMenu.register('.app-row', (row) => {
    const app = appOf(row.dataset.row?.slice(KEY.length));
    return app ? menuOf(app) : [];
});

async function initProjectApps(): Promise<void> {
    bindEvents();
    await listen('project-apps-changed', () => void refreshProjectApps());
    await refreshProjectApps();
}

export { initProjectApps, projectAppsSectionHtml, refreshProjectApps };
