// The ⌘K palette: one box to start a task, open one, go anywhere, or add a project by
// picking one Claude Code worked in or typing its path.

import { call, escapeHtml, invoke, need, setView } from './app.ts';
import {
    addProjectAt,
    agentIcons,
    agentState,
    continueAll,
    createProjectAt,
    holdFromPalette,
    holdPaletteItems,
    interruptedCount,
    newProject,
    projectBadgeHtml,
    selectAgent,
    showEntry,
    showNewTask,
} from './agents.ts';
import { projectTitle } from './agents-logic.ts';
import { continueItems } from './continue-logic.ts';
import { type Item, Palette, type Target } from './palette-logic.ts';
import type { ConversationHit } from './rust/ConversationHit.ts';
import type { Folder } from './rust/Folder.ts';
import type { FoundProject } from './rust/FoundProject.ts';
import { markedPieces } from './settings-search-logic.ts';
import { openSetting, paletteSettings } from './settings-search.ts';
import { openSetup } from './setup.ts';
import { openTaskActions, runInOpenTask } from './actions.ts';
import { currentShortcuts, showShortcuts } from './shortcuts.ts';
import { openUsageHistory } from './usage.ts';
import { closeCodeGraph, openCodeGraph } from './graph.ts';

const paletteState = {
    mode: 'main' as 'main' | 'add',
    query: '',
    index: 0,
    items: [] as Item[],
    /** The projects Claude Code worked in, looked for once each time Add project opens. */
    found: null as FoundProject[] | null,
    /** The folders of the typed path, and which path they're for. */
    folders: [] as Folder[],
    foldersFor: '',
    /** Why the typed path can't be listed. */
    problem: '',
    /** The places in conversations that mention the query, and which query they're for. */
    hits: [] as ConversationHit[],
    hitsFor: '',
};

/** How long typing pauses before conversations are searched. */
const SEARCH_PAUSE_MS = 150;
let searchTimer: ReturnType<typeof setTimeout> | undefined;

function root(): HTMLElement {
    return need('#palette');
}

function input(): HTMLInputElement {
    return need<HTMLInputElement>('#palette-input');
}

function placeholder(): string {
    return paletteState.mode === 'add' ? 'Pick a project, or type a path such as ~/code/shop' : 'Search tasks, conversations and settings…';
}

function computeItems(): Item[] {
    if (paletteState.mode === 'main') {
        const hits = paletteState.hitsFor === paletteState.query.trim() ? paletteState.hits : [];
        return Palette.mainItems(
            currentShortcuts(),
            agentState.projects,
            agentState.agents,
            paletteState.query,
            agentState.archived,
            hits,
            openTaskActions(),
            paletteSettings(paletteState.query),
            holdPaletteItems(),
            continueItems(interruptedCount()),
        );
    }
    return Palette.addItems(paletteState.found ?? [], paletteState.query, paletteState.folders);
}

const icons = {
    webhooks:
        '<svg viewBox="0 0 24 24"><path d="M9 17a3 3 0 1 1-4.5-2.6L8 8.5"/><path d="M15 17h-6"/><path d="M12 4.5a3 3 0 1 1 3.4 4.8L19 15.5"/><circle cx="18" cy="17" r="3"/></svg>',
    requests: '<svg viewBox="0 0 24 24"><path d="M3 12h4l3-8 4 16 3-8h4"/></svg>',
    keyboard: '<svg viewBox="0 0 24 24"><rect x="2.5" y="6" width="19" height="12" rx="2.5"/><path d="M6.5 10h.01M10 10h.01M14 10h.01M17.5 10h.01M8 14h8"/></svg>',
    usage: '<svg viewBox="0 0 24 24"><path d="M4 20h16M7 16v-5M12 16V5M17 16V9"/></svg>',
};

/** Made when asked for: agents.ts and this file load each other, so its icons may not be there yet at start. */
const actionIcons = (): Record<Extract<Target, { kind: 'action' }>['action'], string> => ({
    'new-task': agentIcons.compose,
    'continue-all': agentIcons.play,
    'add-project': agentIcons.folderPlus,
    'new-project': agentIcons.plus,
    mail: agentIcons.mail,
    webhooks: icons.webhooks,
    requests: icons.requests,
    services: agentIcons.database,
    settings: agentIcons.gear,
    setup: agentIcons.checkCircle,
    shortcuts: icons.keyboard,
    'usage-history': icons.usage,
});

/** What an item is, at a glance: its project's badge, or an icon for its kind. */
function iconHtml(target: Target): string {
    const badge = (projectId: string | undefined) => {
        const project = agentState.projects.find((candidate) => candidate.id === projectId);
        return project ? projectBadgeHtml(project) : agentIcons.bot;
    };
    switch (target.kind) {
        case 'action':
            return actionIcons()[target.action];
        case 'project':
            return badge(target.id);
        case 'task': {
            const agent = agentState.agents.find((candidate) => candidate.id === target.id);
            return agent ? badge(agent.project_id) : agentIcons.archive;
        }
        case 'entry':
            return agentIcons.chat;
        case 'run-action':
            return agentIcons.play;
        case 'hold':
            return target.until instanceof Date ? agentIcons.clock : target.until === 'back' ? agentIcons.undo : agentIcons.pause;
        case 'code-map':
            return agentIcons.codeMap;
        case 'setting':
            return agentIcons.gear;
        case 'create':
            return agentIcons.plus;
        case 'found':
        case 'folder':
        case 'choose-folder':
            return agentIcons.folder;
    }
}

/** Text with what was typed marked in it; a path is typed to browse, not to search. */
function markedHtml(text: string): string {
    if (paletteState.mode === 'add' && Palette.isPath(paletteState.query)) return escapeHtml(text);
    return markedPieces(text, paletteState.query)
        .map((piece) => (piece.hit ? `<mark>${escapeHtml(piece.text)}</mark>` : escapeHtml(piece.text)))
        .join('');
}

function footHtml(): string {
    return Palette.keyHints(paletteState.mode, paletteState.items[paletteState.index], paletteState.query)
        .map(({ key, does }) => `<span><kbd class="palette-key">${key}</kbd>${does}</span>`)
        .join('');
}

function itemHtml(item: Item, index: number): string {
    return `
        <button type="button" tabindex="-1" class="palette-item ${item.target.kind === 'entry' ? 'with-snippet' : ''} ${index === paletteState.index ? 'active' : ''}" data-palette-index="${index}" role="option" aria-selected="${index === paletteState.index}">
            <span class="palette-icon" aria-hidden="true">${iconHtml(item.target)}</span>
            <span class="palette-label">${markedHtml(item.label)}</span>
            ${item.hint ? `<span class="palette-hint">${markedHtml(item.hint)}</span>` : ''}
            ${item.shortcut ? `<kbd class="palette-key">${escapeHtml(item.shortcut)}</kbd>` : ''}
        </button>`;
}

function listHtml(): string {
    const items = paletteState.items;
    if (paletteState.mode === 'add' && paletteState.found === null && !Palette.isPath(paletteState.query)) {
        return `<div class="palette-empty">Looking through Claude Code’s history…</div>`;
    }
    if (!items.length) return `<div class="palette-empty">Nothing matches “${escapeHtml(paletteState.query)}”.</div>`;
    let group = '';
    return items
        .map((item, index) => {
            const heading = item.group && item.group !== group ? `<div class="palette-group">${escapeHtml(item.group)}</div>` : '';
            group = item.group;
            return heading + itemHtml(item, index);
        })
        .join('');
}

function renderList(): void {
    paletteState.items = computeItems();
    paletteState.index = Math.min(paletteState.index, Math.max(paletteState.items.length - 1, 0));
    const problem = paletteState.problem ? `<div class="palette-problem">${escapeHtml(paletteState.problem)}</div>` : '';
    need('#palette-list').innerHTML = problem + listHtml();
    need('#palette-foot').innerHTML = footHtml();
    // The first item comes with its group's name over it.
    if (paletteState.index === 0) need('#palette-list').scrollTop = 0;
    else root().querySelector('.palette-item.active')?.scrollIntoView({ block: 'nearest' });
}

function render(): void {
    const crumb = paletteState.mode === 'add' ? `<span class="palette-crumb">Add project</span>` : '';
    root().innerHTML = `
        <div class="palette" role="dialog" aria-label="Command palette">
            <div class="palette-top">
                <svg class="palette-search" viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>
                ${crumb}
                <input id="palette-input" type="text" autocomplete="off" spellcheck="false" placeholder="${escapeHtml(placeholder())}" value="${escapeHtml(paletteState.query)}">
            </div>
            <div class="palette-list" id="palette-list" role="listbox"></div>
            <div class="palette-foot" id="palette-foot"></div>
        </div>`;
    renderList();
    const box = input();
    box.focus();
    box.setSelectionRange(box.value.length, box.value.length);
}

/** Open the palette, on its main list or straight on Add project. */
function openPalette(mode: 'main' | 'add' = 'main'): void {
    paletteState.mode = mode;
    paletteState.query = '';
    paletteState.index = 0;
    paletteState.problem = '';
    paletteState.hits = [];
    paletteState.hitsFor = '';
    root().hidden = false;
    render();
    if (mode === 'add') void loadFound();
}

function closePalette(): void {
    root().hidden = true;
    root().innerHTML = '';
}

async function loadFound(): Promise<void> {
    paletteState.found = null;
    const found = await invoke<FoundProject[]>('find_projects').catch(() => [] as FoundProject[]);
    paletteState.found = found;
    if (!root().hidden && paletteState.mode === 'add') renderList();
}

/** List the folders of the typed path, unless they're already listed. */
async function loadFolders(): Promise<void> {
    const { dir, prefix } = Palette.splitPath(paletteState.query);
    const key = `${dir}\n${prefix}`;
    if (key === paletteState.foldersFor) return;
    paletteState.foldersFor = key;
    try {
        const folders = await invoke<Folder[]>('list_folders', { path: dir || '/', prefix });
        if (paletteState.foldersFor !== key) return;
        paletteState.folders = folders;
        paletteState.problem = '';
    } catch (error) {
        if (paletteState.foldersFor !== key) return;
        paletteState.folders = [];
        paletteState.problem = String(error);
    }
    if (!root().hidden) renderList();
}

/** Search the conversations for the query once typing pauses. */
function searchConversations(): void {
    clearTimeout(searchTimer);
    const query = paletteState.query.trim();
    if (!query || query === paletteState.hitsFor) return;
    searchTimer = setTimeout(() => {
        void invoke<ConversationHit[]>('search_conversations', { query })
            .catch(() => [] as ConversationHit[])
            .then((hits) => {
                if (paletteState.query.trim() !== query || root().hidden || paletteState.mode !== 'main') return;
                paletteState.hits = hits;
                paletteState.hitsFor = query;
                renderList();
            });
    }, SEARCH_PAUSE_MS);
}

function setQuery(query: string): void {
    paletteState.query = query;
    paletteState.index = 0;
    if (input().value !== query) input().value = query;
    if (paletteState.mode === 'add' && Palette.isPath(query)) {
        void loadFolders();
    } else {
        paletteState.problem = '';
    }
    if (paletteState.mode === 'main') searchConversations();
    renderList();
}

/** Close the palette for what was chosen, and the code map, so the change behind it shows. */
function leave(): void {
    closePalette();
    closeCodeGraph();
}

async function choose(target: Target): Promise<void> {
    switch (target.kind) {
        case 'action':
            if (target.action === 'add-project') {
                paletteState.mode = 'add';
                paletteState.query = '';
                paletteState.index = 0;
                render();
                void loadFound();
                return;
            }
            leave();
            if (target.action === 'new-task') showNewTask();
            else if (target.action === 'continue-all') await continueAll();
            else if (target.action === 'new-project') await newProject();
            else if (target.action === 'setup') void openSetup();
            else if (target.action === 'shortcuts') showShortcuts();
            else if (target.action === 'usage-history') void openUsageHistory();
            else setView(target.action);
            return;
        case 'project':
            leave();
            showNewTask(target.id);
            return;
        case 'task':
            leave();
            setView('agents');
            void selectAgent(target.id);
            return;
        case 'run-action':
            leave();
            runInOpenTask(target.id);
            return;
        case 'hold':
            leave();
            holdFromPalette(target.id, target.until);
            return;
        case 'code-map':
            closePalette();
            await openCodeGraph(target.id, projectTitle(target.name));
            return;
        case 'setting':
            leave();
            setView('settings');
            openSetting(target.row);
            return;
        case 'entry':
            leave();
            await showEntry(target.id, target.entry);
            return;
        case 'found':
            leave();
            await addProjectAt(target.path);
            return;
        case 'folder':
            if (!target.repository) {
                // Into the folder, to find the project in it.
                setQuery(`${Palette.splitPath(paletteState.query).dir}${target.path.split('/').at(-1) ?? ''}/`);
                return;
            }
            leave();
            await addProjectAt(target.path);
            return;
        case 'create':
            closePalette();
            await createProjectAt(target.path);
            return;
        case 'choose-folder': {
            leave();
            const path = await call<string | null>('choose_project_folder');
            if (path) await addProjectAt(path);
        }
    }
}

function bindPaletteEvents(): void {
    const palette = root();
    palette.addEventListener('input', (event) => {
        if (event.target instanceof HTMLInputElement) setQuery(event.target.value);
    });
    palette.addEventListener('keydown', (event) => {
        const count = paletteState.items.length;
        if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault();
            paletteState.index = Palette.move(paletteState.index, event.key === 'ArrowDown' ? 1 : -1, count);
            renderList();
        } else if (event.key === 'Enter') {
            event.preventDefault();
            // Kept from the document: a dialog the choice opens would take this Enter as its answer.
            event.stopPropagation();
            const item = paletteState.items[paletteState.index];
            if (item) void choose(item.target).catch(() => {});
        } else if (event.key === 'Tab') {
            // Never on to the page behind, which would get the keys.
            event.preventDefault();
            if (event.shiftKey || paletteState.mode !== 'add' || !Palette.isPath(paletteState.query)) return;
            // Complete the typed path with the highlighted folder.
            const item = paletteState.items[paletteState.index];
            if (item?.target.kind === 'folder') setQuery(`${Palette.splitPath(paletteState.query).dir}${item.label}/`);
        } else if (event.key === 'Escape') {
            event.preventDefault();
            event.stopPropagation();
            closePalette();
        } else if (event.key === 'Backspace' && paletteState.mode === 'add' && paletteState.query === '') {
            // Back to the main list.
            event.preventDefault();
            paletteState.mode = 'main';
            render();
        }
    });
    palette.addEventListener('mousedown', (event) => {
        // A click beside the box closes it. One in it leaves the focus in the field, which takes the keys.
        if (event.target === palette) closePalette();
        else if (event.target !== input()) event.preventDefault();
    });
    palette.addEventListener('click', (event) => {
        const button = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-palette-index]') : null;
        const item = paletteState.items[Number(button?.dataset.paletteIndex)];
        if (item) void choose(item.target).catch(() => {});
    });
    palette.addEventListener('mousemove', (event) => {
        const button = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-palette-index]') : null;
        const index = Number(button?.dataset.paletteIndex ?? -1);
        if (index < 0 || index === paletteState.index) return;
        paletteState.index = index;
        palette.querySelectorAll('.palette-item').forEach((item, at) => {
            item.classList.toggle('active', at === index);
            item.setAttribute('aria-selected', String(at === index));
        });
        need('#palette-foot').innerHTML = footHtml();
    });
}

function initPalette(): void {
    bindPaletteEvents();
}

export { closePalette, initPalette, openPalette };
