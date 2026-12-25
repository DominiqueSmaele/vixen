// The ⌘K palette: one box to start a task, open one, go anywhere, or add a project by
// picking one Claude Code worked in or typing its path.

import { call, escapeHtml, invoke, need, setView } from './app.ts';
import {
    addProjectAt,
    agentState,
    continueAll,
    createProjectAt,
    holdFromPalette,
    holdPaletteItems,
    interruptedCount,
    newProject,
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

function itemHtml(item: Item, index: number): string {
    return `
        <button type="button" class="palette-item ${index === paletteState.index ? 'active' : ''}" data-palette-index="${index}" role="option" aria-selected="${index === paletteState.index}">
            <span class="palette-label">${escapeHtml(item.label)}</span>
            ${item.hint ? `<span class="palette-hint">${escapeHtml(item.hint)}</span>` : ''}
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
    root().querySelector('.palette-item.active')?.scrollIntoView({ block: 'nearest' });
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
        } else if (event.key === 'Tab' && paletteState.mode === 'add' && Palette.isPath(paletteState.query)) {
            // Complete the typed path with the highlighted folder.
            event.preventDefault();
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
        // A click beside the box closes it.
        if (event.target === palette) closePalette();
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
        palette.querySelectorAll('.palette-item').forEach((item, at) => item.classList.toggle('active', at === index));
    });
}

function initPalette(): void {
    bindPaletteEvents();
}

export { closePalette, initPalette, openPalette };
