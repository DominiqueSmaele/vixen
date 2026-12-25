// The editor of one of a task's files, in the panel beside its conversation or changes. files.ts
// places it there. Its text box is made once and moved into each new panel, so drawing the task
// again never touches what's typed, the caret or the undo steps.

import { call, copyText, escapeHtml, pageCovered, showDialog } from './app.ts';
import * as Edit from './edit-file-logic.ts';
import type { AgentFile } from './rust/AgentFile.ts';
import type { FileSave } from './rust/FileSave.ts';

type Editor = {
    draft: Edit.Draft;
    root: HTMLElement;
    area: HTMLTextAreaElement;
    /** How far it was scrolled when the task was last drawn, which it forgets as it moves to another panel. */
    top: number;
    left: number;
    saving: boolean;
    /** Saving was asked for again while it saved. */
    again: boolean;
    /** The user is finishing the task without this edit: it goes with the task, unasked. */
    leftOut: boolean;
};

type Hooks = {
    /** The file was saved: what shows it is drawn again. */
    saved: () => void;
    /** The editor closed: the panel shows the file again. */
    closed: () => void;
};

/** Open editors, by task and path. One with unsaved text stays until it's saved or let go. */
const editors = new Map<string, Editor>();
const keyOf = (agentId: string, path: string) => `${agentId}\n${path}`;

/** The editor the user types in, to put them back in it once the task is drawn again. */
let typingIn: Editor | null = null;

let hooks: Hooks = { saved: () => {}, closed: () => {} };

export function editorOf(agentId: string, path: string): Editor | null {
    return editors.get(keyOf(agentId, path)) ?? null;
}

/** Close the editors nothing was typed in. */
export function closeUntouched(): void {
    for (const [key, editor] of editors) if (!Edit.isUnsaved(editor.draft) && !editor.saving) editors.delete(key);
}

/** Start editing a file that holds `text`. */
export function openEditor(agentId: string, path: string, text: string): Editor {
    const root = document.createElement('div');
    root.className = 'file-edit';
    root.tabIndex = -1;
    const cut = path.lastIndexOf('/') + 1;
    root.innerHTML = `
        <header class="file-head">
            <span class="file-path" title="${escapeHtml(path)}"><span class="file-folder">${escapeHtml(path.slice(0, cut))}</span><span class="file-name">${escapeHtml(path.slice(cut))}</span></span>
            <span class="file-edit-state" role="status"></span>
            <button type="button" class="button button-ghost" data-edit="cancel" title="Stop editing (⎋)"></button>
            <button type="button" class="button button-primary" data-edit="save" title="Save the file (⌘S)">Save</button>
        </header>
        <div class="file-changed" role="alert" hidden>
            <span class="file-changed-text"></span>
            <span class="file-changed-actions">
                <button type="button" class="button" data-edit="copy">Copy My Text</button>
                <button type="button" class="button" data-edit="load">Load Newer Version</button>
            </span>
        </div>
        <div class="file-edit-body">
            <pre class="file-edit-numbers" aria-hidden="true"></pre>
            <textarea class="file-edit-text" aria-label="${escapeHtml(path)}" wrap="off" spellcheck="false" autocomplete="off" autocapitalize="off" autocorrect="off"></textarea>
        </div>`;
    const area = root.querySelector('textarea');
    if (!area) throw new Error('The editor has no text box.');
    const editor: Editor = { draft: Edit.newDraft(agentId, path, text), root, area, top: 0, left: 0, saving: false, again: false, leftOut: false };
    area.value = editor.draft.text;
    area.addEventListener('input', () => {
        editor.draft.text = area.value;
        draw(editor);
    });
    area.addEventListener('scroll', () => {
        followScroll(editor);
    });
    root.addEventListener('keydown', (event) => pressed(editor, event));
    root.addEventListener('click', (event) => {
        const button = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-edit]') : null;
        switch (button?.dataset.edit) {
            case 'save':
                void save(editor);
                break;
            case 'cancel':
                void cancel(editor);
                break;
            case 'copy':
                void copyText(editor.draft.text);
                break;
            case 'load':
                void loadNewer(editor);
                break;
        }
    });
    editors.set(keyOf(agentId, path), editor);
    draw(editor);
    return editor;
}

/** Note how far the editors on screen are scrolled, before the task is drawn again. Scrolling itself is told of too late for that. */
export function rememberScroll(): void {
    for (const editor of editors.values()) {
        if (!editor.area.clientHeight) continue;
        editor.top = editor.area.scrollTop;
        editor.left = editor.area.scrollLeft;
    }
}

/** Put the editor in `panel`, as it was in the one drawn before. */
export function placeEditor(panel: HTMLElement, editor: Editor): void {
    if (editor.root.parentElement === panel) return;
    const { top, left } = editor;
    panel.replaceChildren(editor.root);
    editor.area.scrollTop = top;
    editor.area.scrollLeft = left;
    followScroll(editor);
    if (typingIn === editor) editor.area.focus({ preventScroll: true });
}

/** Put the caret at the start of line `number`, in the middle of the editor. */
export function goToLine({ area, draft }: Editor, number: number): void {
    const offset = Edit.offsetOfLine(draft.text, number);
    area.focus({ preventScroll: true });
    area.setSelectionRange(offset, offset);
    const height = parseFloat(getComputedStyle(area).lineHeight);
    area.scrollTop = Math.max(0, (number - 0.5) * height - area.clientHeight / 2);
}

/** The file was read again: say so when it isn't what the editor opened. */
export function fileWasRead(file: AgentFile, agentId: string): void {
    const editor = editorOf(agentId, file.path);
    // Being saved, it's either: the save says which.
    if (!editor || editor.saving) return;
    editor.draft = Edit.afterRead(editor.draft, file);
    draw(editor);
}

/** Show the draft as it is, all but its text, which only the user changes. */
function draw({ root, draft, saving }: Editor): void {
    const part = <T extends HTMLElement = HTMLElement>(selector: string) => root.querySelector<T>(selector);
    const unsaved = Edit.isUnsaved(draft);
    const state = part('.file-edit-state');
    if (state) state.textContent = saving ? 'Saving…' : unsaved ? 'Unsaved' : '';
    const [saveButton, cancelButton, loadButton] = [part<HTMLButtonElement>('[data-edit="save"]'), part('[data-edit="cancel"]'), part('[data-edit="load"]')];
    if (saveButton) saveButton.disabled = saving || !unsaved;
    if (cancelButton) cancelButton.textContent = unsaved ? 'Cancel' : 'Done';
    const note = Edit.changedNote(draft);
    const [banner, text] = [part('.file-changed'), part('.file-changed-text')];
    if (banner) banner.hidden = !note;
    if (text && text.textContent !== (note?.text ?? '')) text.textContent = note?.text ?? '';
    if (loadButton) loadButton.hidden = !note?.loadable;
    const numbers = part('.file-edit-numbers');
    const count = Edit.lineCount(draft.text);
    if (numbers && numbers.dataset.count !== String(count)) {
        numbers.dataset.count = String(count);
        numbers.textContent = Array.from({ length: count }, (_, index) => index + 1).join('\n');
    }
}

function followScroll({ root, area }: Editor): void {
    const numbers = root.querySelector('.file-edit-numbers');
    if (numbers) numbers.scrollTop = area.scrollTop;
}

function pressed(editor: Editor, event: KeyboardEvent): void {
    // Escape and Enter also end what an input method is writing.
    if (event.isComposing) return;
    if (event.key === 'Escape') void cancel(editor);
    else if (event.key === 'Tab' && event.target === editor.area && !event.metaKey && !event.ctrlKey && !event.altKey) type(editor, event.shiftKey);
    else return;
    event.preventDefault();
    event.stopPropagation();
}

/** Indent, or with `back` the other way, as typed so ⌘Z takes it back. */
function type({ area }: Editor, back: boolean): void {
    const typed = Edit.tab(area.value, area.selectionStart, area.selectionEnd, back);
    if (area.value.slice(typed.from, typed.to) === typed.text) return;
    area.setSelectionRange(typed.from, typed.to);
    document.execCommand(typed.text ? 'insertText' : 'delete', false, typed.text);
    area.setSelectionRange(typed.start, typed.end);
}

async function save(editor: Editor): Promise<void> {
    if (editor.saving) {
        editor.again = true;
        return;
    }
    if (!Edit.isUnsaved(editor.draft)) return;
    const { agentId, path, text, opened } = editor.draft;
    editor.saving = true;
    draw(editor);
    try {
        const answer = await call<FileSave>('save_agent_file', { id: agentId, path, text, expected: opened });
        editor.draft = Edit.afterSave(editor.draft, answer);
        if (answer.saved) hooks.saved();
        else editor.again = false;
    } catch {
        // The toast says why; what was typed stays.
        editor.again = false;
    } finally {
        editor.saving = false;
        draw(editor);
    }
    if (editor.again) {
        editor.again = false;
        await save(editor);
    }
}

/** Stop editing, after asking when that loses what was typed. */
async function cancel(editor: Editor): Promise<void> {
    if (Edit.isUnsaved(editor.draft)) {
        const result = await showDialog({
            title: 'Discard your edit?',
            body: `<p class="dialog-text">What you changed in <code>${escapeHtml(editor.draft.path)}</code> isn’t saved.</p>`,
            actions: [
                { label: 'Keep editing', value: null },
                { label: 'Discard', value: 'discard', className: 'button-danger' },
            ],
        });
        if (!result) {
            editor.area.focus({ preventScroll: true });
            return;
        }
    }
    close(editor);
    hooks.closed();
}

function close(editor: Editor): void {
    editors.delete(keyOf(editor.draft.agentId, editor.draft.path));
    if (typingIn === editor) typingIn = null;
}

/** Edit the file as it is now, after asking when that loses what was typed. */
async function loadNewer(editor: Editor): Promise<void> {
    if (Edit.isUnsaved(editor.draft)) {
        const result = await showDialog({
            title: 'Load the newer version?',
            body: '<p class="dialog-text">It replaces what you typed.</p>',
            actions: [
                { label: 'Cancel', value: null },
                { label: 'Load', value: 'load', className: 'button-danger' },
                { label: 'Copy my text and load', value: 'copy', className: 'button-primary' },
            ],
        });
        if (!result) return;
        if (result.action === 'copy') await copyText(editor.draft.text);
    }
    // The newest the editor heard of, also when it changed again while the dialog was open.
    const text = editor.draft.theirs?.text;
    if (typeof text !== 'string') return;
    const { area } = editor;
    const top = area.scrollTop;
    const caret = area.selectionStart;
    editor.draft = Edit.newDraft(editor.draft.agentId, editor.draft.path, text);
    area.value = editor.draft.text;
    area.focus({ preventScroll: true });
    area.setSelectionRange(caret, caret);
    area.scrollTop = top;
    draw(editor);
}

function unsavedOf(agentId: string): Editor[] {
    return [...editors.values()].filter(({ draft }) => draft.agentId === agentId && Edit.isUnsaved(draft));
}

const namesHtml = (list: Editor[]) => list.map(({ draft }) => `<code>${escapeHtml(draft.path)}</code>`).join(', ');

/**
 * Commit, merge or put away task `agentId` with `finish`, after asking when that leaves out text
 * that isn't saved. Its worktree going away meanwhile is no surprise then.
 */
export async function withoutUnsaved(agentId: string, finish: () => Promise<void>): Promise<void> {
    const list = unsavedOf(agentId);
    if (list.length) {
        const result = await showDialog({
            title: 'Go on without your unsaved edit?',
            body: `<p class="dialog-text">What you changed in ${namesHtml(list)} isn’t saved, so it’s left out.</p>`,
            actions: [
                { label: 'Cancel', value: null },
                { label: 'Go on', value: 'go', className: 'button-primary' },
            ],
        });
        if (!result) return;
    }
    for (const editor of list) editor.leftOut = true;
    try {
        await finish();
    } finally {
        for (const editor of list) editor.leftOut = false;
    }
}

/** The task is gone or archived, and its worktree with it: offer what wasn't saved. */
export async function worktreeGone(agentId: string): Promise<void> {
    const list = unsavedOf(agentId).filter((editor) => !editor.leftOut);
    for (const editor of editors.values()) if (editor.draft.agentId === agentId) close(editor);
    if (!list.length) return;
    const result = await showDialog({
        title: 'Your edit wasn’t saved',
        body: `<p class="dialog-text">The task’s worktree went away while you edited ${namesHtml(list)}.</p>`,
        actions: [
            { label: 'Discard', value: null },
            { label: 'Copy my text', value: 'copy', className: 'button-primary' },
        ],
    });
    if (result) await copyText(list.map(({ draft }) => (list.length > 1 ? `${draft.path}\n\n${draft.text}` : draft.text)).join('\n\n'));
}

export function installEditor(given: Hooks): void {
    hooks = given;
    const editorAt = (event: Event) => [...editors.values()].find(({ area }) => area === event.target) ?? null;
    // Drawing the task again takes the focus from the text box without the user leaving it, so
    // only what they do counts: moving to another box, or a click elsewhere.
    document.addEventListener('focusin', (event) => (typingIn = editorAt(event)));
    document.addEventListener('pointerdown', (event) => {
        if (!editorAt(event)) typingIn = null;
    });
    // ⌘S also works while the focus is in the conversation beside it.
    document.addEventListener(
        'keydown',
        (event) => {
            if (event.key.toLowerCase() !== 's' || !event.metaKey || event.shiftKey || event.altKey || event.ctrlKey || event.isComposing || pageCovered()) return;
            const shown = [...editors.values()].find(({ root }) => root.isConnected && root.checkVisibility());
            if (!shown) return;
            event.preventDefault();
            event.stopPropagation();
            if (!event.repeat) void save(shown);
        },
        true,
    );
}
