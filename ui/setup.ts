// The setup page: what Vixen found on this Mac, each with what to do next. It opens on its
// own the first time, until Start, and from Settings > General any time.

import { call, escapeHtml, invoke, listen, need, relativeTime, toast } from './app.ts';
import { takeProject } from './agents.ts';
import { providerIcon } from './provider-icons.ts';
import { openSettingsSection, takeProviders } from './settings.ts';
import iconUrl from './icon.png';
import { type Row, Setup } from './setup-logic.ts';
import type { BrowserStatus } from './rust/BrowserStatus.ts';
import type { FoundProject } from './rust/FoundProject.ts';
import type { Kind } from './rust/Kind.ts';
import type { Project } from './rust/Project.ts';
import type { Provider } from './rust/Provider.ts';
import type { ProvidersView } from './rust/ProvidersView.ts';
import type { SettingsView } from './rust/SettingsView.ts';
import type { SetupView } from './rust/SetupView.ts';

/** Found projects shown before "Show all". */
const FOUND_SHOWN = 8;
/** Found projects ticked to start with: the most recently used. */
const FOUND_TICKED = 5;

const setupState = {
    view: null as SetupView | null,
    providers: [] as Provider[],
    kinds: [] as Kind[],
    projects: [] as Project[],
    /** Null until "Find my projects" is pressed. */
    found: null as FoundProject[] | null,
    finding: false,
    ticked: new Set<string>(),
    showAll: false,
    /** Buttons whose actions are running, as `action:id`, so they can't be pressed twice. */
    busy: new Set<string>(),
};

const toolIcons: Record<string, string> = {
    git: '<circle cx="6" cy="6" r="2.2"/><circle cx="6" cy="18" r="2.2"/><circle cx="18" cy="8" r="2.2"/><path d="M6 8.2v7.6M18 10.2c0 4-6 3-11 6"/>',
    brew: '<path d="M6 8h10v10a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2zM16 10h2a2 2 0 0 1 0 4h-2M8 4c0 1 1 1 1 2M12 4c0 1 1 1 1 2"/>',
    gh: '<circle cx="6" cy="6" r="2.2"/><circle cx="6" cy="18" r="2.2"/><circle cx="18" cy="18" r="2.2"/><path d="M6 8.2v7.6M18 15.8V10a3 3 0 0 0-3-3h-4M13 5l-2 2 2 2"/>',
    browser: '<circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17M12 3.5c2.5 2.8 2.5 14.2 0 17M12 3.5c-2.5 2.8-2.5 14.2 0 17"/>',
    mail: '<rect x="3.5" y="5.5" width="17" height="13" rx="2"/><path d="m4 7 8 6 8-6"/>',
    folder: '<path d="M3.5 7.5a2 2 0 0 1 2-2h4l2 2h7a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/>',
    plus: '<path d="M12 5v14M5 12h14"/>',
};

function strokeIcon(name: string): string {
    return `<svg class="setup-icon" viewBox="0 0 24 24" aria-hidden="true">${toolIcons[name] ?? ''}</svg>`;
}

const check = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12.5 4.5 4.5L19 7.5"/></svg>';

function rowHtml(row: Row, mark: string): string {
    const status = row.tone === 'ready' ? `${check}<span>${escapeHtml(row.status)}</span>` : `<span>${escapeHtml(row.status)}</span>`;
    const button = row.action
        ? `<button class="button ${row.action.primary ? 'button-primary' : ''}" type="button" data-setup-action="${row.action.id}" data-setup-id="${escapeHtml(row.id)}" ${setupState.busy.has(`${row.action.id}:${row.id}`) ? 'disabled' : ''}>${escapeHtml(row.action.label)}</button>`
        : '';
    return `
        <div class="setup-row" data-setup-row="${escapeHtml(row.id)}">
            <span class="setup-mark">${mark}</span>
            <div class="setup-text">
                <div class="setup-name">${escapeHtml(row.name)}</div>
                <div class="setup-status tone-${row.tone}">${status}${row.detail ? `<span class="setup-detail"> · ${escapeHtml(row.detail)}</span>` : ''}</div>
            </div>
            ${button}
        </div>`;
}

function groupHtml(label: string, body: string): string {
    return `<section class="setup-group"><div class="setup-label">${label}</div><div class="setup-rows">${body}</div></section>`;
}

function agentsHtml(view: SetupView): string {
    const kindOf = (row: Row) => setupState.providers.find((provider) => provider.id === row.id)?.kind ?? row.id;
    const rows = Setup.agentRows(view, setupState.providers, setupState.kinds)
        .map((row) => rowHtml(row, providerIcon(kindOf(row))))
        .join('');
    const more = `
        <button class="setup-row setup-more" type="button" data-setup-action="more-agents">
            <span class="setup-mark">${strokeIcon('plus')}</span>
            <span class="setup-name">Add another provider</span>
            <span class="setup-more-marks">${['anthropic', 'openai', 'google', 'openrouter', 'mistral', 'ollama'].map((kind) => providerIcon(kind)).join('')}</span>
        </button>`;
    return groupHtml('Agents', rows + more);
}

function foundHtml(found: FoundProject[]): string {
    if (!found.length) {
        return `<p class="setup-note">Claude Code hasn’t worked in a git project that isn’t added yet.</p>`;
    }
    const shown = setupState.showAll ? found : found.slice(0, FOUND_SHOWN);
    const items = shown
        .map(
            (project) => `
            <label class="setup-found">
                <input type="checkbox" data-found="${escapeHtml(project.path)}" ${setupState.ticked.has(project.path) ? 'checked' : ''}>
                <span class="setup-found-name">${escapeHtml(project.name)}</span>
                <span class="setup-found-where" title="${escapeHtml(project.path)}">${escapeHtml(Setup.projectWhere(project))}</span>
                <span class="setup-found-when">${escapeHtml(relativeTime(project.last_used))}</span>
            </label>`,
        )
        .join('');
    const more = found.length > shown.length ? `<button class="link-button" type="button" data-setup-action="show-all">Show all ${found.length}</button>` : '';
    const count = setupState.ticked.size;
    return `
        <div class="setup-found-list">${items}</div>
        <div class="setup-found-foot">
            ${more}
            <button class="button button-primary" type="button" data-setup-action="add-found" ${count && !setupState.busy.has('add-found:') ? '' : 'disabled'}>${count === 1 ? 'Add 1 project' : `Add ${count} projects`}</button>
        </div>`;
}

function projectsHtml(): string {
    const added = setupState.projects.length;
    const addedLine = added ? `<span class="setup-detail">${added === 1 ? '1 project added' : `${added} projects added`}</span>` : '';
    const intro = `
        <div class="setup-row">
            <span class="setup-mark">${strokeIcon('folder')}</span>
            <div class="setup-text">
                <div class="setup-name">Bring in your projects ${addedLine}</div>
                <div class="setup-status tone-optional"><span>From Claude Code’s history. Nothing leaves this Mac.</span></div>
            </div>
            ${
                setupState.found === null
                    ? `<button class="button" type="button" data-setup-action="find-projects" ${setupState.finding ? 'disabled' : ''}>${setupState.finding ? 'Looking…' : 'Find my projects'}</button>`
                    : `<button class="button" type="button" data-setup-action="choose-folder">Choose a folder…</button>`
            }
        </div>`;
    return groupHtml('Projects', intro + (setupState.found ? foundHtml(setupState.found) : ''));
}

function toolsHtml(view: SetupView): string {
    return groupHtml(
        'Tools',
        Setup.toolRows(view)
            .map((row) => rowHtml(row, strokeIcon(row.id)))
            .join(''),
    );
}

function renderSetup(): void {
    const root = need('#setup');
    const view = setupState.view;
    if (!view) {
        root.innerHTML = `<div class="setup-column"><p class="setup-note setup-looking">Looking at what’s on this Mac…</p></div>`;
        return;
    }
    const ready = Setup.readyCount(view, setupState.providers, setupState.kinds);
    const [loud, quiet] = Setup.headline(ready);
    const scroll = root.scrollTop;
    root.innerHTML = `
        <div class="setup-drag" data-tauri-drag-region></div>
        <div class="setup-column">
            <header class="setup-head">
                <div>
                    <img class="setup-logo" src="${iconUrl}" alt="">
                    <h1><span class="setup-loud">${escapeHtml(loud)}</span> <span class="setup-quiet">${escapeHtml(quiet)}</span></h1>
                    <p class="setup-summary">${escapeHtml(Setup.summary(ready, setupState.projects.length, Setup.toolRows(view)))}</p>
                </div>
                <button class="button" type="button" data-setup-action="refresh">Check again</button>
            </header>
            ${agentsHtml(view)}
            ${projectsHtml()}
            ${toolsHtml(view)}
            <footer class="setup-foot">
                <span class="setup-foot-hint">Crash reports never include code, prompts or keys. Change this in Settings.</span>
                <button class="button button-primary setup-start" type="button" data-setup-action="start" title="Start (Enter)">Start</button>
            </footer>
        </div>`;
    root.scrollTop = scroll;
}

async function refresh(): Promise<void> {
    const [view, settings, projects] = await Promise.all([invoke<SetupView>('setup_status'), invoke<SettingsView>('get_settings'), invoke<Project[]>('list_projects')]);
    setupState.view = view;
    setupState.providers = settings.providers;
    setupState.kinds = settings.provider_kinds;
    // No project is Vixen's own, not one the user brought in.
    setupState.projects = projects.filter((project) => !project.scratch);
    if (!need('#setup').hidden) renderSetup();
}

/** Show the setup page and look again at what's there. */
async function openSetup(): Promise<void> {
    const root = need('#setup');
    root.hidden = false;
    document.body.classList.add('setup-open');
    renderSetup();
    await refresh().catch((error: unknown) => toast(String(error), 'error'));
}

function closeSetup(): void {
    need('#setup').hidden = true;
    document.body.classList.remove('setup-open');
}

async function findProjects(): Promise<void> {
    setupState.finding = true;
    renderSetup();
    try {
        const found = await call<FoundProject[]>('find_projects');
        setupState.found = found;
        setupState.ticked = new Set(found.slice(0, FOUND_TICKED).map((project) => project.path));
    } finally {
        setupState.finding = false;
        renderSetup();
    }
}

async function addProjects(paths: string[]): Promise<void> {
    const added: Project[] = [];
    for (const path of paths) {
        const project = await call<Project>('add_project', { path }).catch(() => null);
        if (!project) continue;
        takeProject(project);
        added.push(project);
    }
    setupState.projects = [...setupState.projects.filter((known) => !added.some((project) => project.id === known.id)), ...added];
    setupState.found = (setupState.found ?? []).filter((project) => !paths.includes(project.path));
    setupState.ticked = new Set([...setupState.ticked].filter((path) => !paths.includes(path)));
    if (added.length) toast(added.length === 1 ? `Added ${added[0]?.name}` : `Added ${added.length} projects`);
}

async function act(action: string, id: string): Promise<void> {
    switch (action) {
        case 'start':
            await call('finish_setup');
            closeSetup();
            return;
        case 'refresh':
            return refresh();
        case 'sign-in':
            await call('sign_in_to_claude');
            toast('Finish in Terminal, then come back here.');
            return;
        case 'use-key': {
            const result = await call<ProvidersView>('add_provider_from_shell', { kind: id });
            takeProviders(result);
            setupState.providers = result.providers;
            const added = result.providers.at(-1);
            if (added) void invoke<ProvidersView>('refresh_provider_models', { id: added.id }).then(takeProviders, () => {});
            return;
        }
        case 'more-agents':
            closeSetup();
            openSettingsSection('providers');
            return;
        case 'mail-settings':
            closeSetup();
            openSettingsSection('mail');
            return;
        case 'get-browser':
            await call<BrowserStatus>('install_browser').then((browser) => {
                // As it is by now: the rest was looked at again during the download.
                setupState.view = setupState.view && { ...setupState.view, browser };
            });
            return;
        case 'install-git':
            return call('open_url', { url: 'https://git-scm.com/download/mac' });
        case 'get-brew':
            return call('open_url', { url: 'https://brew.sh' });
        case 'get-gh':
            return call('open_url', { url: 'https://cli.github.com' });
        case 'find-projects':
            return findProjects();
        case 'show-all':
            setupState.showAll = true;
            return;
        case 'add-found':
            return addProjects([...setupState.ticked]);
        case 'choose-folder': {
            const path = await call<string | null>('choose_project_folder');
            if (path) await addProjects([path]);
            return;
        }
    }
}

function bindSetupEvents(): void {
    const root = need('#setup');
    root.addEventListener('click', (event) => {
        const button = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-setup-action]') : null;
        if (!button || button.matches(':disabled')) return;
        const action = button.dataset.setupAction ?? '';
        const id = button.dataset.setupId ?? '';
        const key = `${action}:${id}`;
        if (setupState.busy.has(key)) return;
        setupState.busy.add(key);
        // Drawn disabled at once, before a second click can land on it.
        button.setAttribute('disabled', '');
        act(action, id)
            .catch(() => {})
            .finally(() => {
                setupState.busy.delete(key);
                if (!root.hidden) renderSetup();
            });
    });
    root.addEventListener('change', (event) => {
        const box = event.target;
        if (!(box instanceof HTMLInputElement) || !box.dataset.found) return;
        if (box.checked) setupState.ticked.add(box.dataset.found);
        else setupState.ticked.delete(box.dataset.found);
        renderSetup();
    });
    // Signing in happens in Terminal: look again on coming back.
    window.addEventListener('focus', () => {
        if (!root.hidden) void refresh().catch(() => {});
    });
    window.addEventListener('vixen:providers-changed', (event) => {
        if (!(event instanceof CustomEvent)) return;
        const detail = event.detail as { providers: Provider[]; kinds: Kind[] };
        setupState.providers = detail.providers;
        setupState.kinds = detail.kinds;
        if (!root.hidden) renderSetup();
    });
    document.addEventListener('keydown', (event) => {
        if (root.hidden || !need('#dialog').hidden) return;
        // Escape closes it without finishing, so it opens again next time.
        if (event.key === 'Escape') closeSetup();
        // Enter starts, unless a button or box has the keyboard.
        if (event.key === 'Enter' && !(event.target instanceof HTMLButtonElement || event.target instanceof HTMLInputElement)) {
            event.preventDefault();
            root.querySelector<HTMLButtonElement>('.setup-start')?.click();
        }
    });
}

async function initSetup(): Promise<void> {
    bindSetupEvents();
    await listen<BrowserStatus>('browser-changed', ({ payload }) => {
        if (!setupState.view) return;
        setupState.view = { ...setupState.view, browser: payload };
        if (!need('#setup').hidden) renderSetup();
    });
    if (await invoke<boolean>('needs_setup')) await openSetup();
}

export { closeSetup, initSetup, openSetup };
