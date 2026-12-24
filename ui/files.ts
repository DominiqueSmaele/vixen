// Files beside the conversation: names of files in replies become links, and a click opens the
// file next to the conversation with what the task changed in it. agents.ts places the panel.

import { $, call, copyText, escapeHtml } from './app.ts';
import { hiddenLabel } from './diff-logic.ts';
import { diffTableHtml, drawsSideBySide, shownDiff } from './diff.ts';
import * as Files from './files-logic.ts';
import type { AgentFile } from './rust/AgentFile.ts';
import type { FileDiff } from './rust/FileDiff.ts';

type Tab = 'changes' | 'file';
type OpenFile = {
    agentId: string;
    path: string;
    line: number | null;
    /** The tab the user picked; until then, the changes when there are any. */
    tab: Tab | null;
    file: AgentFile | null;
    error: string | null;
};

const icons = {
    editor: '<svg viewBox="0 0 24 24"><path d="m8 8-4 4 4 4M16 8l4 4-4 4"/></svg>',
    copy: '<svg viewBox="0 0 24 24"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h9"/></svg>',
    cross: '<svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6 6 18"/></svg>',
};

let open: OpenFile | null = null;
/** The newest read, so an older answer that comes later is dropped. */
let reading = 0;

/** What the panel was last drawn with, to draw it again when it gets wider or narrower. */
let drawn: { diffs: FileDiff[] | null; sideBySide: boolean } = { diffs: null, sideBySide: false };
const panelWidth = new ResizeObserver(() => {
    const width = $('#file-panel')?.clientWidth;
    if (width && drawsSideBySide(width) !== drawn.sideBySide) drawFile(drawn.diffs);
});

/** What each task's names turned out to be: a path, or null for no such file. */
const known = new Map<string, Map<string, string | null>>();
/** Names asked about and not answered yet, by task. */
const asked = new Map<string, Set<string>>();

/** Whether a file of task `id` shows beside its conversation. */
export function fileIsOpen(id: string): boolean {
    return open?.agentId === id;
}

export function closeFile(): void {
    open = null;
    reading++;
}

/** The task may have made files since: ask again about names that weren't one. */
export function forgetMissingFiles(id: string): void {
    const names = known.get(id);
    for (const [name, path] of names ?? []) if (path === null) names?.delete(name);
}

/** Make the files named in the replies under `root` links, asking Rust about names not seen before. */
export function linkFiles(root: ParentNode, id: string): void {
    const names = known.get(id) ?? new Map<string, string | null>();
    known.set(id, names);
    const waiting = asked.get(id) ?? new Set<string>();
    asked.set(id, waiting);
    const unknown = new Set<string>();
    root.querySelectorAll<HTMLElement>('.message-assistant .markdown :is([data-file], code):not([data-open-file])').forEach((element) => {
        // A block of code isn't a name, and a link's own label is linked with it.
        if (element.closest('pre, a') || element.parentElement?.closest('[data-file]')) return;
        const mention = Files.mention(element.dataset.file ?? element.textContent ?? '');
        if (!mention) return;
        const path = names.get(mention.name);
        if (path === undefined) {
            if (!waiting.has(mention.name)) unknown.add(mention.name);
            return;
        }
        if (path === null) return;
        element.dataset.openFile = path;
        if (mention.line) element.dataset.openLine = String(mention.line);
        element.classList.add('file-link');
        element.title = `Open ${path}`;
        element.setAttribute('role', 'link');
        element.tabIndex = 0;
    });
    if (!unknown.size) return;
    const list = [...unknown];
    list.forEach((name) => waiting.add(name));
    call<(string | null)[]>('find_agent_files', { id, names: list })
        .then((paths) => {
            list.forEach((name, index) => names.set(name, paths[index] ?? null));
            // Drawn again meanwhile, perhaps for another task.
            const body = $('#agent-body');
            if (body?.dataset.filesOf === id) linkFiles(body, id);
        })
        .catch(() => {})
        .finally(() => list.forEach((name) => waiting.delete(name)));
}

function changesHtml(diff: FileDiff, id: string, sideBySide: boolean): string {
    const shown = shownDiff(diff, id);
    return `${shown.hidden ? `<div class="diff-hidden">${escapeHtml(hiddenLabel(shown.hidden))}</div>` : ''}${diffTableHtml(shown, sideBySide)}`;
}

function textHtml(shown: OpenFile, diff: FileDiff | null): string {
    if (shown.error) return `<div class="file-note">${escapeHtml(shown.error)}</div>`;
    if (!shown.file) return '<div class="file-note"><span class="spinner"></span> Loading…</div>';
    if (shown.file.text === null) return `<div class="file-note">${escapeHtml(shown.file.problem ?? '')}</div>`;
    const lines = Files.fileLines(shown.file.text, diff);
    if (!lines.length) return '<div class="file-note">This file is empty.</div>';
    const rows = lines.map(
        (line) =>
            `<tr class="diff-line ${line.added ? 'added' : ''} ${line.number === shown.line ? 'file-line-named' : ''}"><td class="diff-number">${line.number}</td><td class="diff-text">${escapeHtml(line.text)}</td></tr>`,
    );
    return `<table class="diff-table">${rows.join('')}</table>`;
}

/** Draw the open file in its panel, keeping the place read to unless `jump` goes to the line named. */
export function drawFile(diffs: FileDiff[] | null, { jump = false }: { jump?: boolean } = {}): void {
    const panel = $('#file-panel');
    if (!panel || !open) return;
    const diff = diffs?.find((file) => file.path === open?.path) ?? null;
    const tab = diff ? (open.tab ?? (open.line ? 'file' : 'changes')) : 'file';
    // Out of sight it has no width: it's drawn again if it needs to once it shows.
    drawn = { diffs, sideBySide: panel.clientWidth ? drawsSideBySide(panel.clientWidth) : drawn.sideBySide };
    panelWidth.disconnect();
    panelWidth.observe(panel);
    const scroll = panel.dataset.shown === `${tab}:${open.path}` ? (panel.querySelector('.file-body')?.scrollTop ?? 0) : 0;
    const cut = open.path.lastIndexOf('/') + 1;
    const tabHtml = (value: Tab, label: string) =>
        `<button type="button" role="tab" aria-selected="${tab === value}" class="${tab === value ? 'active' : ''}" data-file-tab="${value}">${label}</button>`;
    panel.dataset.shown = `${tab}:${open.path}`;
    panel.innerHTML = `
        <header class="file-head">
            <span class="file-path" title="${escapeHtml(open.path)}"><span class="file-folder">${escapeHtml(open.path.slice(0, cut))}</span><span class="file-name">${escapeHtml(open.path.slice(cut))}</span></span>
            ${diff ? `<span class="additions">+${diff.additions}</span><span class="deletions">−${diff.deletions}</span>` : ''}
            <button type="button" class="icon-button" data-file-action="editor" title="Open in Editor">${icons.editor}</button>
            <button type="button" class="icon-button" data-file-action="copy" title="Copy Path">${icons.copy}</button>
            <button type="button" class="icon-button" data-file-action="close" title="Close the file">${icons.cross}</button>
        </header>
        ${diff ? `<div class="file-tabs"><div class="segmented" role="tablist">${tabHtml('changes', 'Changes')}${tabHtml('file', 'File')}</div></div>` : ''}
        <div class="file-body">${tab === 'changes' && diff ? changesHtml(diff, open.agentId, drawn.sideBySide) : textHtml(open, diff)}</div>`;
    const body = panel.querySelector('.file-body');
    if (body) body.scrollTop = scroll;
    if (jump) panel.querySelector('.file-line-named')?.scrollIntoView({ block: 'center' });
}

/** Read the open file again, as the agent may have changed it, and draw it with `diffs()`. */
export async function readFile(diffs: () => FileDiff[] | null, { jump = false }: { jump?: boolean } = {}): Promise<void> {
    if (!open) return;
    const { agentId: id, path } = open;
    const request = ++reading;
    const result = await call<AgentFile>('read_agent_file', { id, path }).then(
        (file) => ({ file, error: null }),
        (error: unknown) => ({ file: null, error: error instanceof Error ? error.message : String(error) }),
    );
    if (request !== reading || !open) return;
    Object.assign(open, result);
    drawFile(diffs(), { jump });
}

type Hooks = {
    agentId: () => string | null;
    diffs: () => FileDiff[] | null;
    /** Draw the task again, with or without the panel. */
    redraw: () => void;
};

/** Open files named in `main`'s conversation on a click or Enter, and run the panel's buttons. */
export function installFiles(main: HTMLElement, { agentId, diffs, redraw }: Hooks): void {
    const show = (link: HTMLElement): void => {
        const id = agentId();
        const path = link.dataset.openFile;
        if (!id || !path) return;
        const isNew = !fileIsOpen(id);
        open = { agentId: id, path, line: Number(link.dataset.openLine) || null, tab: null, file: null, error: null };
        if (isNew) redraw();
        else drawFile(diffs());
        void readFile(diffs, { jump: true });
    };
    main.addEventListener('click', (event) => {
        const target = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-open-file], [data-file-tab], [data-file-action]') : null;
        if (!target) return;
        // Selecting a name to copy it doesn't open it.
        if (target.dataset.openFile) {
            if (!getSelection()?.toString()) show(target);
            return;
        }
        if (!open) return;
        if (target.dataset.fileTab) {
            open.tab = target.dataset.fileTab === 'changes' ? 'changes' : 'file';
            drawFile(diffs(), { jump: open.tab === 'file' });
            $(`[data-file-tab="${open.tab}"]`)?.focus();
            return;
        }
        switch (target.dataset.fileAction) {
            case 'editor':
                call('open_agent_file', { id: open.agentId, path: open.path }).catch(() => {});
                break;
            case 'copy':
                void copyText(open.path);
                break;
            case 'close':
                closeFile();
                redraw();
                break;
        }
    });
    main.addEventListener('keydown', (event) => {
        if (event.key !== 'Enter' || !(event.target instanceof HTMLElement) || !event.target.dataset.openFile) return;
        event.preventDefault();
        show(event.target);
    });
}
