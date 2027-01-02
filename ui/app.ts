import { ContextMenu, type MenuEntry } from './context-menu.ts';
import { fileSize } from './attachments-logic.ts';
import * as EnvLogic from './env-logic.ts';
import type { EnvLine } from './env-logic.ts';
import type { LinkCheck } from './rust/LinkCheck.ts';
import type { LogLine } from './rust/LogLine.ts';
import type { MailDetail } from './rust/MailDetail.ts';
import type { MailServerStatus } from './rust/MailServerStatus.ts';
import type { MailSummary } from './rust/MailSummary.ts';
import type { Relay } from './rust/Relay.ts';
import type { ServiceView } from './rust/ServiceView.ts';
import type { Status } from './rust/Status.ts';
import type { Usage } from './rust/Usage.ts';
import type { Spending } from './rust/Spending.ts';
import { agentState } from './agents.ts';
import { projectTitle } from './agents-logic.ts';
import * as MailLogic from './mail-logic.ts';
import * as ServicesLogic from './services-logic.ts';
import { setServicesSubtitle } from './services-tabs.ts';
import * as SettingsLogic from './settings-logic.ts';
import { listKeyFor } from './shortcuts-logic.ts';
import { currentShortcuts } from './shortcuts.ts';
import { openBrowser } from './browse.ts';
import { openDatabases } from './databases.ts';
import { selectMenuHtml } from './select-menu.ts';
import { sendsMessage } from './sending.ts';
import { openSettingsSection, renderSettingsMail } from './settings.ts';
import { openUsageHistory } from './usage.ts';
import { closeCodeGraph } from './graph.ts';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

/** The mail and services views, and what the sidebar's footer shows. */
type AppState = {
    view: string;
    mails: MailSummary[];
    /** Mails that arrived since the list was last drawn, to highlight. */
    newIds: Set<string>;
    selectedId: string | null;
    detail: MailDetail | null;
    tab: string;
    device: string;
    /** The preview's colours: as written, or darkened the way a mail app does it. */
    scheme: MailLogic.Scheme;
    search: string;
    /** The mails whose body says what was searched for last, by that search. */
    bodyHits: MailLogic.BodyHits | null;
    services: ServiceView[];
    smtp: MailServerStatus | null;
    /** What the log drawer shows: a service's id, or `agent:<id>` for an agent's app. */
    logServiceId: string | null;
    usage: Usage | null;
    /** What agents spent in the last seven days. */
    spending: Spending | null;
    /** How each mail's links fared when last checked, by mail id. */
    linkChecks: Record<string, LinkCheck[]>;
    /** The mail whose links are being checked. */
    checkingLinks: string | null;
    /** The inbox shown: a project's name, '' for apps that didn't sign in, or null for all. */
    inbox: string | null;
    inboxMenuOpen: boolean;
};

const state: AppState = {
    view: 'mail',
    mails: [],
    newIds: new Set(),
    selectedId: null,
    detail: null,
    tab: 'html',
    device: 'desktop',
    scheme: 'light',
    search: '',
    bodyHits: null,
    services: [],
    smtp: null,
    logServiceId: null,
    usage: null,
    spending: null,
    linkChecks: {},
    checkingLinks: null,
    inbox: null,
    inboxMenuOpen: false,
};

/** The first element matching `selector`, or null. `T` is the kind of element it is. */
const $ = <T extends HTMLElement = HTMLElement>(selector: string): T | null => document.querySelector<T>(selector);

/** An element index.html always has. A missing one is a bug in Vixen, so this throws. */
function need<T extends HTMLElement = HTMLElement>(selector: string): T {
    const element = document.querySelector<T>(selector);
    if (!element) throw new Error(`Vixen's page has no ${selector}.`);
    return element;
}

/** Whether something covers the page, so a list's keys mustn't act on the view underneath. */
function pageCovered(): boolean {
    return ['#dialog', '#code-graph', '#setup', '#palette'].some((selector) => !need(selector).hidden);
}

/**
 * The element an event happened in, or its nearest ancestor, matching `selector`. It asks the
 * target for `closest` rather than use instanceof, because the mail preview's elements belong
 * to the preview's own frame.
 */
function closest<T extends Element = HTMLElement>(event: Event, selector: string): T | null {
    const target = event.target as Partial<Element> | null;
    return (target?.closest?.(selector) as T | null | undefined) ?? null;
}

const htmlEscapes: Record<string, string> = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
const escapeHtml = (value: string | number | boolean | null | undefined): string => String(value ?? '').replace(/[&<>"']/g, (c) => htmlEscapes[c] ?? c);

const icons: Record<string, string> = {
    mail: '<svg viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="3"/><path d="m4 7 8 6 8-6"/></svg>',
    paperclip: '<svg viewBox="0 0 24 24"><path d="m21 11-8.6 8.6a5 5 0 0 1-7-7l8.5-8.5a3.3 3.3 0 0 1 4.7 4.7l-8.5 8.5a1.7 1.7 0 0 1-2.4-2.4l7.9-7.9"/></svg>',
    send: '<svg viewBox="0 0 24 24"><path d="M21 3 10 14"/><path d="m21 3-7 18-4-7-7-4z"/></svg>',
    trash: '<svg viewBox="0 0 24 24"><path d="M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/></svg>',
    eye: '<svg viewBox="0 0 24 24"><path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12Z"/><circle cx="12" cy="12" r="3"/></svg>',
    download: '<svg viewBox="0 0 24 24"><path d="M12 4v11m0 0-4-4m4 4 4-4M5 20h14"/></svg>',
    desktop: '<svg viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/></svg>',
    tablet: '<svg viewBox="0 0 24 24"><rect x="5" y="3" width="14" height="18" rx="2"/><path d="M11 18h2"/></svg>',
    mobile: '<svg viewBox="0 0 24 24"><rect x="7" y="3" width="10" height="18" rx="2"/><path d="M11 18h2"/></svg>',
    copy: '<svg viewBox="0 0 24 24"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h9"/></svg>',
    logs: '<svg viewBox="0 0 24 24"><path d="M4 6h16M4 12h10M4 18h13"/></svg>',
    folder: '<svg viewBox="0 0 24 24"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/></svg>',
    more: '<svg viewBox="0 0 24 24"><path d="M5 12h.01M12 12h.01M19 12h.01" stroke-width="2.6"/></svg>',
    chevron: '<svg viewBox="0 0 24 24"><path d="m9 6 6 6-6 6"/></svg>',
    plus: '<svg viewBox="0 0 24 24"><path d="M12 5v14M5 12h14"/></svg>',
    code: '<svg viewBox="0 0 24 24"><path d="m8 8-4 4 4 4M16 8l4 4-4 4"/></svg>',
    redis: '<svg viewBox="0 0 24 24"><path d="m12 3 9 4.5-9 4.5-9-4.5Z"/><path d="m3 12 9 4.5 9-4.5"/><path d="m3 16.5 9 4.5 9-4.5"/></svg>',
    mysql: '<svg viewBox="0 0 24 24"><ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6"/><path d="M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"/></svg>',
    postgres:
        '<svg viewBox="0 0 24 24"><path d="M12 3c-4.5 0-7 2.6-7 6.3 0 2.6 1 4.5 2 6 .9 1.4 1 3.4 1 4.7 0 .6.6 1 1.2.8 1.4-.5 1.8-2 1.8-3.3"/><path d="M12 3c4.5 0 7 2.6 7 6.3 0 2.6-1 4.5-2 6-.9 1.4-1 3.4-1 4.7 0 .6-.6 1-1.2.8-1.4-.5-1.8-2-1.8-3.3"/><circle cx="9.5" cy="9" r=".8"/><circle cx="14.5" cy="9" r=".8"/><path d="M10 13.5c1.2.8 2.8.8 4 0"/></svg>',
    meilisearch: '<svg viewBox="0 0 24 24"><circle cx="11" cy="11" r="6.5"/><path d="m20 20-4.4-4.4"/><path d="M8.5 11h5"/></svg>',
    typesense: '<svg viewBox="0 0 24 24"><circle cx="11" cy="11" r="6.5"/><path d="m20 20-4.4-4.4"/><path d="M11 8v6M9 8h4"/></svg>',
    mongodb: '<svg viewBox="0 0 24 24"><path d="M12 3c3 3.5 5 7 5 10.5S14.8 19 12 20c-2.8-1-5-3-5-6.5S9 6.5 12 3Z"/><path d="M12 9v12"/></svg>',
    memcached: '<svg viewBox="0 0 24 24"><rect x="4" y="5" width="16" height="14" rx="2"/><path d="M8 9v6M12 9v6M16 9v6"/></svg>',
    s3: '<svg viewBox="0 0 24 24"><ellipse cx="12" cy="6" rx="8" ry="2.5"/><path d="m4 6 2.2 13c.2 1.1 2.7 2 5.8 2s5.6-.9 5.8-2L20 6"/></svg>',
};

const serviceColors: Record<string, string> = {
    redis: 'linear-gradient(135deg, #ff5a4a, #c9271c)',
    mysql: 'linear-gradient(135deg, #2b9bb8, #00617a)',
    postgres: 'linear-gradient(135deg, #5a8fd0, #2c5b91)',
    meilisearch: 'linear-gradient(135deg, #ff7eb3, #e2387f)',
    typesense: 'linear-gradient(135deg, #b16dff, #6d28d9)',
    mongodb: 'linear-gradient(135deg, #4cc26a, #13843a)',
    memcached: 'linear-gradient(135deg, #9aa6b5, #56606e)',
    s3: 'linear-gradient(135deg, #f7a13d, #c9600c)',
};

const avatarColors = ['#5b47e0', '#e2387f', '#0ea5e9', '#16a34a', '#d97706', '#9333ea', '#0d9488', '#dc2626'];

// ---- Helpers ----------------------------------------------------------------

/** Call a Tauri command; a failure shows its error and still rejects. Bytes go as they are, with what they're for in `options`. */
async function call<T = unknown>(command: string, args: Record<string, unknown> | Uint8Array = {}, options?: { headers: Record<string, string> }): Promise<T> {
    try {
        return await invoke<T>(command, args, options);
    } catch (error) {
        toast(String(error), 'error');
        throw error;
    }
}

function toast(message: string, kind: 'success' | 'error' = 'success'): void {
    const element = document.createElement('div');
    element.className = `toast ${kind}`;
    element.innerHTML = `<span class="dot"></span><span>${escapeHtml(message)}</span>`;
    need('#toasts').appendChild(element);

    setTimeout(
        () => {
            element.classList.add('leaving');
            setTimeout(() => element.remove(), 220);
        },
        kind === 'error' ? 6000 : 3000,
    );
}

/** Put `text` on the clipboard and say so, unless `quiet`: a button that shows it was copied itself. */
async function copyText(text: string, { quiet = false }: { quiet?: boolean } = {}): Promise<void> {
    try {
        await navigator.clipboard.writeText(text);
    } catch {
        const area = document.createElement('textarea');
        area.value = text;
        document.body.appendChild(area);
        area.select();
        document.execCommand('copy');
        area.remove();
    }
    if (!quiet) toast('Copied to clipboard');
}

/** The stack the user last picked for .env lines: plain URLs, or a framework's own names. */
function currentStack(): string {
    return EnvLogic.stackOf(localStorage.getItem('vixen.stack')).id;
}

function mailEnvLines(): EnvLine[] {
    return EnvLogic.mailLines(currentStack(), state.smtp?.port ?? 2525);
}

/** `.env` lines for 'mail' or a service id, in the stack picked. */
function envLinesFor(source: string): EnvLine[] {
    if (source === 'mail') return mailEnvLines();
    const service = serviceById(source);
    return service ? EnvLogic.serviceLines(currentStack(), service.id, service.port, service.key) : [];
}

/** How many stack pickers were drawn: each needs an id of its own, as Mail and Settings show the same lines. */
let stackPickers = 0;

/** A card with the `.env` lines for 'mail' or a service, under a stack picker and Copy; every one on screen follows the pick. */
function stackEnvHtml(source: string): string {
    const lines = envLinesFor(source);
    const text = lines.map(([key, value]) => `${key}=${value}`).join('\n');
    const rows = lines.map(([key, value]) => `<div><span class="env-key">${escapeHtml(key)}</span>=<span class="env-value">${escapeHtml(value)}</span></div>`).join('');
    const options = EnvLogic.STACKS.map(({ id, label }) => ({ value: id, label }));
    return `
        <div class="stack-env" data-stack-env="${escapeHtml(source)}">
            <div class="stack-env-head">
                ${selectMenuHtml({ id: `stack-${++stackPickers}`, name: 'Stack', value: currentStack(), options, className: 'stack-picker' })}
                <button type="button" class="button button-ghost" title="Copy all lines" data-copy="${escapeHtml(text)}">${icons.copy} Copy</button>
            </div>
            <div class="env-lines">${rows}</div>
        </div>`;
}

/** Show every card's lines for `stack`; the keyboard's focus stays on the picker it was on. */
function pickStack(stack: string): void {
    localStorage.setItem('vixen.stack', stack);
    document.querySelectorAll<HTMLElement>('[data-stack-env]').forEach((element) => {
        const focused = element.contains(document.activeElement);
        const drawn = document.createElement('template');
        drawn.innerHTML = stackEnvHtml(element.dataset.stackEnv ?? '').trim();
        const card = drawn.content.firstElementChild;
        if (!card) return;
        element.replaceWith(card);
        if (focused) card.querySelector<HTMLElement>('[data-select-toggle]')?.focus();
    });
}

/**
 * A dropdown with grouped options. `toggle` and `option` are the data attributes the caller
 * listens for: `data-${toggle}` opens it, `data-${option}="value"` picks a value.
 */
/** A choice in a dropdown; `model` is its tooltip when it differs from the label. */
type Choice = { value: string; label: string; model?: string };

function choiceMenuHtml({
    toggle,
    option,
    value,
    label,
    groups,
    open,
    className = '',
    align = 'right',
    header = '',
    icon = '',
    detail = '',
    title = '',
}: {
    toggle: string;
    option: string;
    /** The picked value; null when nothing is picked, as in an "Add …" menu. */
    value: string | null;
    label: string;
    /** Each group may have a mark of its own: trusted markup, never user text. */
    groups: { label: string; icon?: string; options: Choice[] }[];
    open: boolean;
    className?: string;
    align?: 'left' | 'right';
    /** Shown above the options, such as other choices that belong with them. */
    header?: string;
    /** A mark before the label: trusted markup, never user text. */
    icon?: string;
    /** Quieter text after the label, such as the effort after a model. */
    detail?: string;
    /** The button's tooltip. */
    title?: string;
}): string {
    const chevron = '<svg viewBox="0 0 24 24"><path d="m7 10 5 5 5-5"/></svg>';
    const check = '<svg viewBox="0 0 24 24"><path d="m5 12 5 5L20 7"/></svg>';
    const groupHeader = (group: { label: string; icon?: string }) => `<div class="dropdown-group">${group.icon ?? ''}${escapeHtml(group.label)}</div>`;
    const menu = groups
        .map(
            (group) => `
                ${groups.length > 1 || header ? groupHeader(group) : ''}
                ${group.options
                    .map(
                        (choice) => `
                            <button type="button" role="option" aria-selected="${choice.value === value}" class="dropdown-option ${choice.value === value ? 'selected' : ''}" data-${option}="${escapeHtml(choice.value)}" title="${escapeHtml(choice.model ?? choice.label)}">
                                <span class="dropdown-option-label">${escapeHtml(choice.label)}</span>${choice.value === value ? check : ''}
                            </button>`,
                    )
                    .join('')}`,
        )
        .join('');
    return `
        <div class="dropdown ${open ? 'open' : ''} ${className}">
            <button type="button" class="dropdown-button" data-${toggle}="1" aria-haspopup="listbox" aria-expanded="${open}" ${title ? `title="${escapeHtml(title)}"` : ''}>
                ${icon}<span class="dropdown-button-label">${escapeHtml(label)}</span>${detail ? `<span class="dropdown-button-detail">${escapeHtml(detail)}</span>` : ''}${chevron}
            </button>
            ${open ? `<div class="dropdown-menu dropdown-menu-${align}" role="listbox">${header ? `${header}<div class="dropdown-scroll">${menu}</div>` : menu}</div>` : ''}
        </div>`;
}

/** The bare address in "Name <address>". */
function emailAddress(address: string | null | undefined): string {
    return /<(.+)>$/.exec(address ?? '')?.[1] ?? address ?? '';
}

function displayName(address: string | null | undefined): string {
    const match = /^(.*?)\s*<(.+)>$/.exec(address ?? '');
    return match ? match[1] || match[2] : address || 'Unknown sender';
}

function initials(address: string | null | undefined): string {
    const name = displayName(address).replace(/@.*/, '');
    const parts = name.split(/[\s._-]+/).filter(Boolean);
    return ((parts[0]?.[0] ?? '?') + (parts[1]?.[0] ?? '')).toUpperCase();
}

function colorFor(text: string | null | undefined): string {
    let hash = 0;
    for (const char of text ?? '') {
        hash = (hash * 31 + char.charCodeAt(0)) | 0;
    }
    return avatarColors[Math.abs(hash) % avatarColors.length];
}

function relativeTime(iso: string): string {
    const date = new Date(iso);
    const seconds = (Date.now() - date.getTime()) / 1000;
    const today = new Date();
    const yesterday = new Date(Date.now() - 86400000);

    if (seconds < 45) return 'Just now';
    if (seconds < 3600) return `${Math.round(seconds / 60)} min ago`;
    if (date.toDateString() === today.toDateString()) return date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    if (date.toDateString() === yesterday.toDateString()) return 'Yesterday';
    return date.toLocaleDateString([], { day: 'numeric', month: 'short' });
}

function fullDate(iso: string): string {
    return new Date(iso).toLocaleString([], { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit', second: '2-digit' });
}

function extension(name: string): string {
    const match = /\.([a-z0-9]{1,4})$/i.exec(name);
    return match ? match[1] : 'file';
}

/**
 * Draw `element` again as `html`, keeping what was typed in its fields and the caret of the one
 * being typed in, for a part that redraws when the backend reports a change. Fields are told
 * apart by their id, or their form's id and their name.
 */
function redrawKeepingTyped(element: Element, html: string): void {
    const key = (field: HTMLInputElement | HTMLTextAreaElement) => field.id || `${field.form?.id ?? ''}:${field.name}`;
    const fields = (root: Element) => [...root.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>('input, textarea')];
    // A field whose value is still the one it was drawn with holds nothing typed.
    const typed = new Map(fields(element).flatMap((field) => (field.value !== field.defaultValue ? [[key(field), field.value] as const] : [])));
    const active = document.activeElement;
    const focused = (active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement) && element.contains(active) ? active : null;
    const caret = focused ? { key: key(focused), start: focused.selectionStart, end: focused.selectionEnd } : null;

    const template = document.createElement('template');
    template.innerHTML = html;
    const fresh = template.content.firstElementChild;
    if (!fresh) return;
    element.replaceWith(fresh);
    for (const field of fields(fresh)) {
        const value = typed.get(key(field));
        if (value !== undefined) field.value = value;
        if (caret && key(field) === caret.key) {
            field.focus();
            // Some inputs, such as numbers, have no caret to put back.
            if (caret.start !== null && caret.end !== null) field.setSelectionRange(caret.start, caret.end);
        }
    }
}

// ---- Dialog -----------------------------------------------------------------

/** A button of a dialog; a null value cancels it. */
type DialogAction = { label: string; value: string | null; className?: string };

/** The button chosen, and what the field held. Null when the dialog was cancelled. */
type DialogResult = { action: string; value: string | undefined } | null;

/** Cancel the dialog that is open; null while none is. */
let cancelOpenDialog: (() => void) | null = null;

/**
 * A modal dialog with a message, an optional field (input properties, or a few rows with
 * `multiline`) and buttons. With `filling`, the field waits for that text, such as a message
 * a model writes, and takes it unless something was typed; confirming sooner leaves it empty.
 * There is one dialog at a time: opening one cancels the one before it.
 */
function showDialog({
    title,
    body,
    input,
    filling,
    actions,
    wide = false,
}: {
    title: string;
    body?: string;
    /** Room for a chart or a table rather than a sentence. */
    wide?: boolean;
    input?: Partial<HTMLInputElement> & { multiline?: boolean; rows?: number; waiting?: string };
    filling?: Promise<string>;
    actions: DialogAction[];
}): Promise<DialogResult> {
    // Its Enter and Escape go with it, so a key meant for this dialog can't answer that one.
    cancelOpenDialog?.();
    return new Promise((resolve) => {
        const dialog = need('#dialog');
        dialog.querySelector('.dialog')?.classList.toggle('wide', wide);
        need('#dialog-title').textContent = title;
        need('#dialog-body').innerHTML = body ?? '';

        let field: HTMLInputElement | HTMLTextAreaElement | null = null;
        if (input) {
            // multiline: a few rows; the key that sends messages confirms, any other Enter adds a line.
            const { multiline, waiting, ...props } = input;
            if (multiline) {
                const area = document.createElement('textarea');
                area.rows = 4;
                field = area;
            } else {
                field = document.createElement('input');
            }
            field.className = multiline ? 'input dialog-textarea' : 'input';
            Object.assign(field, props);
            need('#dialog-body').appendChild(field);
            if (filling) fillWhenWritten(field, filling, waiting ?? 'Writing…', () => !dialog.hidden);
        }

        const close = (value: DialogResult) => {
            dialog.hidden = true;
            cancelOpenDialog = null;
            document.removeEventListener('keydown', onKey);
            resolve(value);
        };
        const onKey = (event: KeyboardEvent) => {
            if (event.key === 'Escape') close(null);
            // A focused button, such as Cancel, does what it says on Enter, and nothing more.
            if (event.target instanceof HTMLButtonElement) return;
            // Enter confirms, except in a dialog's own text areas, where it starts a new line.
            const ownTextarea = event.target instanceof HTMLTextAreaElement && event.target !== field;
            const confirms = field instanceof HTMLTextAreaElement ? sendsMessage(event) : event.key === 'Enter';
            if (confirms && !ownTextarea) {
                event.preventDefault();
                const last = actions.at(-1)?.value;
                close(last == null ? null : { action: last, value: field?.value });
            }
        };

        need('#dialog-actions').innerHTML = '';
        for (const action of actions) {
            const button = document.createElement('button');
            button.className = `button ${action.className ?? ''}`;
            button.textContent = action.label;
            const chosen = action.value;
            button.onclick = () => close(chosen === null ? null : { action: chosen, value: field?.value });
            need('#dialog-actions').appendChild(button);
        }

        dialog.hidden = false;
        cancelOpenDialog = () => close(null);
        document.addEventListener('keydown', onKey);
        const typeable = field && !field.disabled ? field : null;
        (typeable ?? need('#dialog-actions').querySelector<HTMLButtonElement>('button:last-of-type'))?.focus();
        // A longer text is there to change, not to be typed over by the first key.
        if (typeable instanceof HTMLTextAreaElement) typeable.setSelectionRange(typeable.value.length, typeable.value.length);
        else typeable?.select();
    });
}

/** Keep a dialog's field waiting, saying `waiting`, until `text` comes; then put it in and let it be edited. */
function fillWhenWritten(field: HTMLInputElement | HTMLTextAreaElement, text: Promise<string>, waiting: string, open: () => boolean): void {
    const placeholder = field.placeholder;
    field.disabled = true;
    field.placeholder = waiting;
    field.classList.add('writing');
    void text
        .catch(() => '')
        .then((written) => {
            // A later dialog has its own field: this one is gone.
            if (!field.isConnected) return;
            if (!field.value) field.value = written;
            field.disabled = false;
            field.placeholder = placeholder;
            field.classList.remove('writing');
            if (open()) {
                field.focus();
                field.setSelectionRange(0, 0);
                field.scrollTop = 0;
            }
        });
}

// ---- Navigation -------------------------------------------------------------

function setView(view: string): void {
    if (!SettingsLogic.isView(view)) return;
    // The code map covers the whole window: what changes behind it is shown.
    closeCodeGraph();
    state.view = view;
    document.querySelectorAll<HTMLElement>('.nav-item').forEach((item) => item.classList.toggle('active', item.dataset.view === view));
    document.querySelectorAll('.view').forEach((section) => section.classList.toggle('active', section.id === `view-${view}`));
    window.dispatchEvent(new CustomEvent('vixen:view-changed', { detail: view }));
}

function renderCounts() {
    const unread = state.mails.filter((mail) => !mail.read).length;
    const mailCount = need('#nav-mail-count');
    mailCount.hidden = unread === 0;
    mailCount.textContent = SettingsLogic.badgeText(unread);

    const running = state.services.filter((service) => service.status.state === 'running').length;
    const servicesCount = need('#nav-services-count');
    servicesCount.hidden = running === 0;
    servicesCount.textContent = SettingsLogic.badgeText(running);

    const shown = inboxMails();
    const shownUnread = shown.filter((mail) => !mail.read).length;
    const total = shown.length;
    need('#mail-subtitle').textContent = total === 0 ? '' : shownUnread > 0 ? `${shownUnread} unread` : `${total} ${total === 1 ? 'mail' : 'mails'}`;
    renderInboxPicker();
}

/** The mail in the inbox picked. */
function inboxMails(): MailSummary[] {
    return state.mails.filter((mail) => MailLogic.inInbox(mail, state.inbox));
}

/** The inbox picker, once mail came from more than one place. */
function renderInboxPicker(): void {
    const picker = need('#inbox-picker');
    const found = MailLogic.inboxes(state.mails);
    // A picked inbox that emptied stays pickable, so the view doesn't jump.
    if (state.inbox !== null && !found.some((inbox) => inbox.value === state.inbox)) found.push({ value: state.inbox, label: MailLogic.inboxLabel(state.inbox), unread: 0 });
    if (found.length < 2) {
        picker.innerHTML = '';
        return;
    }
    const count = (unread: number) => (unread ? ` (${unread})` : '');
    const total = found.reduce((sum, inbox) => sum + inbox.unread, 0);
    picker.innerHTML = choiceMenuHtml({
        toggle: 'inbox-menu',
        option: 'inbox',
        value: state.inbox ?? '*',
        label: MailLogic.inboxLabel(state.inbox),
        groups: [
            {
                label: 'Inboxes',
                options: [{ value: '*', label: `All inboxes${count(total)}` }, ...found.map((inbox) => ({ value: inbox.value, label: `${inbox.label}${count(inbox.unread)}` }))],
            },
        ],
        open: state.inboxMenuOpen,
        className: 'inbox-picker',
        align: 'left',
    });
}

function pickInbox(value: string): void {
    state.inbox = value === '*' ? null : value;
    state.inboxMenuOpen = false;
    if (state.selectedId && !inboxMails().some((mail) => mail.id === state.selectedId)) {
        state.selectedId = null;
        state.detail = null;
        renderMailDetail();
    }
    renderMailList();
}

// ---- Mail -------------------------------------------------------------------

function filteredMails() {
    return MailLogic.searchMails(inboxMails(), state.search, state.bodyHits);
}

/** How long typing pauses before mail bodies are searched. */
const BODY_SEARCH_DELAY = 150;
let bodySearch: ReturnType<typeof setTimeout> | undefined;

/** Search the bodies too, which only Rust has, and draw the list again with what that finds. */
function searchBodies(): void {
    clearTimeout(bodySearch);
    const query = state.search;
    if (!query.trim()) return;
    bodySearch = setTimeout(() => {
        void call<string[]>('search_mail_bodies', { query })
            // Without an answer the list says what it knows, rather than searching for ever.
            .catch(() => [])
            .then((ids) => {
                // Typed on meanwhile: a later search answers for that.
                if (state.search !== query) return;
                state.bodyHits = { query, ids: new Set(ids) };
                renderMailList();
            });
    }, BODY_SEARCH_DELAY);
}

function renderMailList() {
    const list = need('#mail-list');
    const mails = filteredMails();

    if (state.mails.length === 0) {
        list.innerHTML = '<div class="list-empty">No mail yet</div>';
    } else if (mails.length === 0) {
        const searching = state.search.trim() !== '' && state.bodyHits?.query !== state.search;
        list.innerHTML = `<div class="list-empty">${searching ? 'Searching…' : 'No mail matches your search'}</div>`;
    } else {
        // In "All inboxes", each mail says which project it came from.
        const showInboxes = state.inbox === null && MailLogic.inboxes(state.mails).length > 1;
        list.innerHTML = mails
            .map((mail) => {
                const inbox = showInboxes && mail.inbox ? `<span class="mail-item-inbox">${escapeHtml(mail.inbox)}</span>` : '';
                const classes = ['mail-item', mail.read ? '' : 'unread', mail.id === state.selectedId ? 'selected' : '', state.newIds.has(mail.id) ? 'new' : ''].join(' ');
                return `
                    <button class="${classes}" data-id="${escapeHtml(mail.id)}">
                        ${mail.read ? '' : '<span class="mail-item-unread"></span>'}
                        <div class="mail-item-top">
                            <span class="mail-item-from">${escapeHtml(displayName(mail.from))}<span class="mail-item-to"> to ${escapeHtml(mail.to.map(displayName).join(', '))}</span></span>
                            <span class="mail-item-meta">${inbox}${mail.has_attachments ? icons.paperclip : ''}${escapeHtml(relativeTime(mail.received_at))}</span>
                        </div>
                        <div class="mail-item-subject">${escapeHtml(mail.subject)}</div>
                        <div class="mail-item-preview">${escapeHtml(mail.preview)}</div>
                    </button>`;
            })
            .join('');
    }

    state.newIds.clear();
    renderCounts();
}

function renderMailDetail() {
    const container = need('#mail-detail');
    const detail = state.detail;

    if (!detail) {
        const noMail = state.mails.length === 0;
        container.innerHTML = `
            <div class="empty" data-tauri-drag-region>
                <div class="empty-icon">${icons.mail}</div>
                <div class="empty-title">${noMail ? 'Waiting for mail' : 'No mail selected'}</div>
                <div>${noMail ? 'Add this to your app’s .env to catch what it sends.' : 'Choose a mail from the list to read it.'}</div>
                ${noMail ? stackEnvHtml('mail') : ''}
            </div>`;
        return;
    }

    const mail = detail.summary;
    const recipients = [`To ${mail.to.join(', ')}`];
    if (detail.cc.length) recipients.push(`Cc ${detail.cc.join(', ')}`);
    const bcc = MailLogic.bccRecipients(mail.envelope_to, mail.to, detail.cc);
    if (bcc.length) recipients.push(`Bcc ${bcc.join(', ')}`);

    const attachments = detail.attachments
        .map(
            (attachment) => `
            <div class="attachment">
                <div class="attachment-icon">${escapeHtml(extension(attachment.name))}</div>
                <div class="attachment-body">
                    <div class="attachment-name" title="${escapeHtml(attachment.name)}">${escapeHtml(attachment.name)}</div>
                    <div class="attachment-size">${fileSize(attachment.size)}</div>
                </div>
                <button class="icon-button" title="Open" data-open-attachment="${attachment.index}">${icons.eye}</button>
                <button class="icon-button" title="Save to Downloads" data-save-attachment="${attachment.index}">${icons.download}</button>
            </div>`,
        )
        .join('');

    const tab = (id: string, label: string, disabled = false) =>
        `<button data-tab="${id}" class="${state.tab === id ? 'active' : ''}" ${disabled ? 'disabled' : ''}>${label}</button>`;
    const deviceNames: Record<string, string> = { desktop: 'Desktop width', tablet: 'Tablet width', mobile: 'Phone width' };
    const device = (id: string) =>
        `<button data-device="${id}" title="${deviceNames[id]}" aria-label="${deviceNames[id]}" class="${state.device === id ? 'active' : ''}">${icons[id]}</button>`;
    const schemes = MailLogic.SCHEMES.map(
        (scheme) =>
            `<button data-scheme="${scheme.id}" title="${escapeHtml(scheme.help)}" aria-pressed="${state.scheme === scheme.id}" class="${state.scheme === scheme.id ? 'active' : ''}">${escapeHtml(scheme.label)}</button>`,
    ).join('');

    container.innerHTML = `
        <div class="detail-header" data-tauri-drag-region>
            <div class="detail-actions">
                <button class="icon-button" id="release-mail" title="Send to a real inbox">${icons.send}</button>
                <button class="icon-button danger" id="delete-mail" title="Delete (⌫)">${icons.trash}</button>
            </div>
            <h2 class="detail-subject">${escapeHtml(mail.subject)}</h2>
            <div class="detail-people">
                <div class="avatar" style="background:${colorFor(mail.from)}">${escapeHtml(initials(mail.from))}</div>
                <div>
                    <div class="detail-from">${escapeHtml(mail.from || 'Unknown sender')}</div>
                    <div class="detail-recipients">${recipients.map(escapeHtml).join('<br>')}</div>
                </div>
                <div class="detail-date"><span>${escapeHtml(fullDate(mail.received_at))}</span><span>${fileSize(mail.size)}</span></div>
            </div>
            ${attachments ? `<div class="attachments">${attachments}</div>` : ''}
        </div>
        <div class="detail-tabs">
            <div class="segmented">
                ${tab('html', 'HTML', !detail.html)}
                ${tab('text', 'Text', !detail.text)}
                ${tab('source', 'Source')}
                ${tab('headers', 'Headers')}
                ${tab('links', `Links${detail.links.length ? ` ${detail.links.length}` : ''}`)}
                ${tab('apps', `Mail apps${detail.issues.length ? ` ${detail.issues.length}` : ''}`)}
            </div>
        </div>
        <div class="preview-controls" ${state.tab === 'html' ? '' : 'hidden'}>
            <div class="segmented" role="group" aria-label="Colours: light, or dark the way a mail app makes it">${schemes}</div>
            <div class="segmented" role="group" aria-label="Width">${device('desktop')}${device('tablet')}${device('mobile')}</div>
        </div>
        <div class="detail-body" id="detail-body"></div>`;

    renderMailBody();
}

function renderMailBody() {
    const body = $('#detail-body');
    const detail = state.detail;
    if (!body || !detail) return;

    if (state.tab === 'html' && detail.html) {
        body.innerHTML = `<div class="preview-stage ${state.scheme === 'light' ? '' : 'dark'}" style="height:100%"><iframe class="preview-frame ${state.device}" sandbox="allow-same-origin allow-scripts" style="height:100%"></iframe></div>`;
        const frame = body.querySelector('iframe');
        if (!frame) return;
        frame.addEventListener('load', () => {
            // Links open in the browser instead of inside the preview.
            frame.contentDocument?.addEventListener('click', (event) => {
                // An image map's areas are links too.
                const link = closest<HTMLAnchorElement | HTMLAreaElement>(event, 'a[href], area[href]');
                if (!link) return;
                event.preventDefault();
                // A link to a place in the mail, such as “Back to top”, scrolls the preview there.
                const anchor = MailLogic.anchorName(link.getAttribute('href'));
                if (anchor !== null) {
                    const place = anchor ? (frame.contentDocument?.getElementById(anchor) ?? frame.contentDocument?.getElementsByName(anchor)[0]) : null;
                    if (place) place.scrollIntoView();
                    else frame.contentWindow?.scrollTo({ top: 0 });
                    return;
                }
                call('open_url', { url: link.href }).catch(() => {});
            });
            // The preview is its own page, so it gets Vixen's menu too: links and selected text.
            frame.contentDocument?.addEventListener('contextmenu', (event) => {
                if (event.altKey) return;
                event.preventDefault();
                const box = frame.getBoundingClientRect();
                const selection = frame.contentWindow?.getSelection()?.toString() ?? '';
                const link = closest(event, 'a[href]');
                ContextMenu.open(box.left + event.clientX, box.top + event.clientY, ContextMenu.join(ContextMenu.linkAndSelectionItems(link, selection.trim() ? selection : '')));
            });
            frame.contentDocument?.addEventListener('mousedown', () => ContextMenu.close());
        });
        // Scripts are allowed in the sandbox only so WebKit runs the listeners above; previewHtml's policy keeps the mail's own out.
        frame.srcdoc = MailLogic.previewHtml(detail.html, state.scheme);
    } else if (state.tab === 'links') {
        body.innerHTML = linksHtml(detail);
    } else if (state.tab === 'apps') {
        const issues = detail.issues
            .map((issue) => `<div class="issue-row"><div class="issue-title">${escapeHtml(issue.title)}</div><div class="link-note">${escapeHtml(issue.detail)}</div></div>`)
            .join('');
        body.innerHTML = `<div class="links-view"><div class="links-head">${escapeHtml(MailLogic.issueSummary(detail.issues, !!detail.html))}</div>${issues}</div>`;
    } else if (state.tab === 'headers') {
        const rows = detail.headers.map(([name, value]) => `<tr><td>${escapeHtml(name)}</td><td>${escapeHtml(value)}</td></tr>`).join('');
        body.innerHTML = `<table class="headers-table">${rows}</table>`;
    } else {
        const content = state.tab === 'source' ? detail.source : (detail.text ?? '');
        body.innerHTML = `<pre class="code-view">${escapeHtml(content)}</pre>`;
    }
}

function linksHtml(detail: MailDetail): string {
    const id = detail.summary.id;
    const checks = state.linkChecks[id];
    const checking = state.checkingLinks === id;
    const rows = MailLogic.linkRows(detail.links, checks)
        .map(
            (row) => `
            <div class="link-row ${row.state}">
                <span class="link-state">${escapeHtml(row.label)}</span>
                <div class="link-text">
                    <button class="link-url mono" data-open-link="${escapeHtml(row.url)}" title="Open in your browser">${escapeHtml(row.url)}</button>
                    ${row.note ? `<div class="link-note">${escapeHtml(row.note)}</div>` : ''}
                </div>
            </div>`,
        )
        .join('');
    const actions = detail.links.length
        ? `<button class="button" data-check-links="false" ${checking ? 'disabled' : ''}>${checking ? 'Checking…' : checks ? 'Check Again' : 'Check Links'}</button>
           ${MailLogic.hasSkippedOneTime(checks) && !checking ? '<button class="button button-ghost" data-check-links="true" title="Opening a one-time link can use it up">Include One-Time Links</button>' : ''}`
        : '';
    return `
        <div class="links-view">
            <div class="links-head"><span>${escapeHtml(MailLogic.linkSummary(detail.links, checks))}</span><span class="links-actions">${actions}</span></div>
            ${rows}
        </div>`;
}

async function checkLinks(includeOneTime: boolean): Promise<void> {
    const id = state.selectedId;
    if (!id) return;
    state.checkingLinks = id;
    renderMailBody();
    try {
        state.linkChecks[id] = await call<LinkCheck[]>('check_mail_links', { id, includeOneTime });
    } finally {
        state.checkingLinks = null;
        if (state.selectedId === id && state.tab === 'links') renderMailBody();
    }
}

async function selectMail(id: string): Promise<void> {
    state.selectedId = id;
    renderMailList();

    const detail = await call<MailDetail>('get_mail', { id });
    if (state.selectedId !== id) return;

    state.detail = detail;
    if (state.tab === 'html' && !detail.html) state.tab = 'text';
    if (state.tab === 'text' && !detail.text) state.tab = detail.html ? 'html' : 'source';

    const summary = state.mails.find((mail) => mail.id === id);
    if (summary) summary.read = true;

    renderMailList();
    renderMailDetail();
}

/** Send the open mail on to real addresses, through the server set up in Settings > Mail. */
async function releaseSelectedMail(): Promise<void> {
    const id = state.selectedId;
    if (!id) return;
    const relay = await call<Relay>('get_relay');
    if (!relay.host) {
        const setUp = await showDialog({
            title: 'Set up a mail server first',
            body: 'Add a mail server in Settings > Mail to send this.',
            actions: [
                { label: 'Cancel', value: null },
                { label: 'Open Settings', value: 'open' },
            ],
        });
        if (setUp) openSettingsSection('mail');
        return;
    }
    const result = await showDialog({
        title: 'Send to a real inbox',
        body: `Sent as is through ${escapeHtml(relay.host)}. Separate addresses with commas.`,
        input: { value: relay.last_to, placeholder: 'you@example.com', spellcheck: false },
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Send', value: 'send' },
        ],
    });
    const to = result?.value?.trim();
    if (!to) return;
    await call('release_mail', { id, to });
    toast(`Sent to ${to}.`);
}

async function deleteSelectedMail() {
    if (state.selectedId) await deleteMail(state.selectedId);
}

/** Mails being deleted: Backspace pressed again meanwhile deletes nothing more. */
const deleting = new Set<string>();

/** Delete a mail; deleting the open one moves on to the next. */
async function deleteMail(id: string): Promise<void> {
    if (deleting.has(id)) return;
    deleting.add(id);
    try {
        await deleteMailNow(id);
    } finally {
        deleting.delete(id);
    }
}

async function deleteMailNow(id: string): Promise<void> {
    if (id !== state.selectedId) {
        await call('delete_mail', { id });
        state.mails = state.mails.filter((mail) => mail.id !== id);
        renderMailList();
        return;
    }

    const visible = filteredMails();
    const index = visible.findIndex((mail) => mail.id === id);
    const next = visible[index + 1] ?? visible[index - 1];

    await call('delete_mail', { id });
    state.mails = state.mails.filter((mail) => mail.id !== id);
    state.selectedId = null;
    state.detail = null;

    if (next) {
        void selectMail(next.id);
    } else {
        renderMailList();
        renderMailDetail();
    }
}

function moveSelection(step: number): void {
    const visible = filteredMails();
    if (visible.length === 0) return;

    const index = visible.findIndex((mail) => mail.id === state.selectedId);
    const next = visible[Math.min(Math.max(index + step, 0), visible.length - 1)];
    if (next && next.id !== state.selectedId) {
        void selectMail(next.id);
        requestAnimationFrame(() => document.querySelector(`.mail-item[data-id="${CSS.escape(next.id)}"]`)?.scrollIntoView({ block: 'nearest' }));
    }
}

function renderSmtp() {
    const status = SettingsLogic.smtpStatus(state.smtp);
    const alert = need('#nav-mail-alert');
    alert.hidden = status.tone !== 'error';
    alert.title = status.detail;
    renderSettingsMail();
    if (!state.detail) renderMailDetail();
}

// ---- Services ---------------------------------------------------------------

const statusLabels: Record<Status['state'], string> = {
    not_installed: 'Not installed',
    installing: 'Installing…',
    stopped: 'Stopped',
    starting: 'Starting…',
    running: 'Running',
    stopping: 'Stopping…',
    error: 'Error',
};

function renderServices() {
    const installed = state.services.filter((service) => service.installed);
    const available = state.services.filter((service) => !service.installed);
    const group = (title: string, help: string, rows: string[]) =>
        rows.length
            ? `<section class="service-group"><header><h2>${title}</h2>${help ? `<span>${help}</span>` : ''}</header><div class="service-grid">${rows.join('')}</div></section>`
            : '';
    need('#service-groups').innerHTML = group('Installed', '', installed.map(serviceCard)) + group('Available', 'Homebrew installs them', available.map(availableCard));

    setServicesSubtitle('services', ServicesLogic.servicesSummary(state.services));
    need('#start-all').toggleAttribute('disabled', !state.services.some(ServicesLogic.canStart));
    need('#stop-all').toggleAttribute('disabled', !state.services.some(ServicesLogic.isOn));
    renderCounts();
}

/** What every service's card starts with: its icon, its name and version, and what it is. */
function serviceHeadHtml(service: ServiceView, control: string): string {
    const version = service.version ? `<span class="version" title="${escapeHtml(service.version)}">${escapeHtml(ServicesLogic.shownVersion(service.version))}</span>` : '';
    return `
        <div class="service-main">
            <div class="service-icon" style="background:${serviceColors[service.kind]}">${icons[service.kind]}</div>
            <div class="service-info">
                <div class="service-name">${escapeHtml(service.name)}${version}</div>
                <div class="service-description" title="${escapeHtml(service.description)}">${escapeHtml(service.description)}</div>
            </div>
            ${control}
        </div>`;
}

/** What went wrong, on the service's card. */
function serviceErrorHtml(service: ServiceView): string {
    return service.status.state === 'error' ? `<div class="service-error">${escapeHtml(service.status.message)}</div>` : '';
}

/** An installed service: its switch, how it stands and what to do with it. The rest is in its menu. */
function serviceCard(service: ServiceView): string {
    const id = escapeHtml(service.id);
    const status = service.status.state;
    const running = status === 'running';
    const on = ServicesLogic.isOn(service);
    const busy = ['installing', 'starting', 'stopping'].includes(status);
    const tone = running ? 'ok' : busy ? 'warning' : status === 'error' ? 'error' : 'off';
    const whileRunning = (attribute: string, label: string, help: string) =>
        `<button type="button" class="button" data-${attribute}="${id}" ${running ? '' : `disabled title="${help}"`}>${label}</button>`;
    const toggle = `<button type="button" class="switch ${on ? 'on' : ''} ${busy ? 'busy' : ''}" data-toggle="${id}" role="switch" aria-checked="${on}" aria-label="${escapeHtml(service.name)}" title="${on ? 'Stop' : 'Start'}"
        ${busy && status !== 'starting' ? 'disabled' : ''}></button>`;
    return `
        <article class="service-card ${running ? 'running' : ''}" data-service="${id}">
            ${serviceHeadHtml(service, toggle)}
            ${serviceErrorHtml(service)}
            <div class="service-meta">
                <span class="status-text ${tone}"><span class="dot"></span>${statusLabels[status]}</span>
                <button type="button" class="port-button" data-port="${id}" ${on || busy ? 'disabled title="Stop the service to change its port"' : 'title="Change port"'}>Port <strong>${service.port}</strong></button>
                ${service.autostart ? '<span>Starts with Vixen</span>' : ''}
            </div>
            <div class="service-footer">
                ${service.can_create_database ? whileRunning('databases', 'Databases', 'Start it to see its databases') : ''}
                ${service.kind === 's3' ? whileRunning('new-bucket', 'New Bucket', 'Start it to add a bucket') : ''}
                ${['redis', 'mongodb'].includes(service.kind) ? whileRunning('browse', 'Browse', 'Start it to browse it') : ''}
                <span class="service-more">
                    <button type="button" class="icon-button" data-env="${id}" title=".env lines for your app">${icons.code}</button>
                    <button type="button" class="icon-button" data-logs="${id}" title="Logs">${icons.logs}</button>
                    <button type="button" class="icon-button" data-service-menu="${id}" aria-haspopup="menu" title="More">${icons.more}</button>
                </span>
            </div>
        </article>`;
}

/** A service that can be installed. */
function availableCard(service: ServiceView): string {
    const id = escapeHtml(service.id);
    const installing = service.status.state === 'installing';
    const install = `<button type="button" class="button" data-install="${id}" title="brew install ${escapeHtml(service.install)}" ${installing ? 'disabled' : ''}>${installing ? '<span class="spinner"></span> Installing…' : 'Install'}</button>`;
    return `
        <article class="service-card" data-service="${id}">
            ${serviceHeadHtml(service, install)}
            ${serviceErrorHtml(service)}
            ${installing ? `<div class="service-footer"><button type="button" class="button button-ghost" data-logs="${id}">Show Progress</button></div>` : ''}
        </article>`;
}

function serviceById(id: string): ServiceView | undefined {
    return state.services.find((service) => service.id === id);
}

async function toggleService(id: string): Promise<void> {
    const service = serviceById(id);
    if (!service) return;
    const running = ['running', 'starting'].includes(service.status.state);

    try {
        await call(running ? 'stop_service' : 'start_service', { id });
    } catch {
        // The error toast is already shown.
    }
}

async function changePort(id: string): Promise<void> {
    const service = serviceById(id);
    if (!service) return;
    const result = await showDialog({
        title: `${service.name} port`,
        body: 'Pick the port this service listens on.',
        input: { type: 'number', min: '1024', max: '65535', value: String(service.port) },
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Save', value: 'save', className: 'button-primary' },
        ],
    });
    if (!result) return;
    const port = SettingsLogic.parsePort(result.value);
    if (port === null) {
        toast(SettingsLogic.PORT_PROBLEM, 'error');
        return;
    }
    await call('set_service_port', { id, port });
}

/** Ask for a name and make a bucket of that name in S3 storage. */
async function createBucket(id: string): Promise<void> {
    const result = await showDialog({
        title: 'New bucket',
        body: 'Small letters, numbers and -.',
        input: { placeholder: 'my-app', spellcheck: false },
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Create', value: 'create', className: 'button-primary' },
        ],
    });
    if (!result?.value) return;
    toast(await call<string>('create_database', { id, name: result.value.trim() }));
}

/** Run another version beside a service. */
async function addVersion(id: string): Promise<void> {
    state.services = await call<ServiceView[]>('add_service_version', { id });
    renderServices();
}

/** A service's menu, under its button. */
function showServiceMenu(button: HTMLElement, id: string): void {
    const service = serviceById(id);
    if (!service) return;
    const box = button.getBoundingClientRect();
    ContextMenu.openUnder(box, serviceMenu(service));
}

async function removeVersion(id: string): Promise<void> {
    const service = serviceById(id);
    if (!service) return;
    const choice = await showDialog({
        title: `Remove ${service.name}?`,
        body: 'Homebrew keeps it installed. Keep its data to pick up where you left off.',
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Delete Data', value: 'delete', className: 'button-danger' },
            { label: 'Keep Data', value: 'keep', className: 'button-primary' },
        ],
    });
    if (!choice) return;
    state.services = await call<ServiceView[]>('remove_service_version', { id, deleteData: choice.action === 'delete' });
    renderServices();
}

function showEnv(id: string): void {
    const service = serviceById(id);
    if (!service) return;
    void showDialog({
        title: `${service.name} in your app`,
        body: `<p>Add this to your project’s <code>.env</code>.</p>${stackEnvHtml(service.id)}`,
        actions: [{ label: 'Done', value: 'done', className: 'button-primary' }],
    });
}

// ---- Logs -------------------------------------------------------------------

function logLineHtml(line: string): string {
    const className = /^[▶■✓$]/.test(line) ? 'log-mark' : /^✕|\b(ERROR|FATAL|PANIC|Error:)\b/.test(line) ? 'log-error' : '';
    return className ? `<span class="${className}">${escapeHtml(line)}</span>\n` : `${escapeHtml(line)}\n`;
}

async function openLogs(id: string): Promise<void> {
    const service = serviceById(id);
    if (!service) return;
    const lines = await call<string[]>('service_logs', { id });
    openLogDrawer({ key: id, title: `${service.name} log`, subtitle: service.data_dir, lines, empty: 'Nothing logged yet.' });
}

/** What the log drawer's Stop button does, for output that can be stopped from it. */
let stopLogged: (() => void) | null = null;

/** Show lines in the log drawer; `appendLog` adds to it while `key` is what it shows. */
function openLogDrawer({ key, title, subtitle, lines, empty }: { key: string; title: string; subtitle: string; lines: string[]; empty: string }): void {
    state.logServiceId = key;
    need('#log-title').textContent = title;
    showLogState(key, subtitle, null);
    need('#log-output').innerHTML = lines.length ? lines.map(logLineHtml).join('') : `<span class="log-empty">${escapeHtml(empty)}</span>`;

    need('#drawer-backdrop').hidden = false;
    need('#log-drawer').classList.add('open');
    need('#log-drawer').setAttribute('aria-hidden', 'false');
    requestAnimationFrame(() => {
        const output = need('#log-output');
        output.scrollTop = output.scrollHeight;
    });
}

/** Say under the drawer's title how what `key` shows stands, with a Stop button while it can be stopped. */
function showLogState(key: string, subtitle: string, stop: (() => void) | null): void {
    if (state.logServiceId !== key) return;
    need('#log-subtitle').textContent = subtitle;
    stopLogged = stop;
    need('#log-stop').hidden = !stop;
}

/** The key of what the log drawer shows, or null while it's closed. */
function shownLog(): string | null {
    return state.logServiceId;
}

function closeLogs() {
    state.logServiceId = null;
    need('#drawer-backdrop').hidden = true;
    need('#log-drawer').classList.remove('open');
    need('#log-drawer').setAttribute('aria-hidden', 'true');
}

function appendLog({ id, line }: LogLine): void {
    if (state.logServiceId !== id) return;

    const output = need('#log-output');
    output.querySelector('.log-empty')?.remove();
    const atBottom = output.scrollHeight - output.scrollTop - output.clientHeight < 40;
    output.insertAdjacentHTML('beforeend', logLineHtml(line));
    if (atBottom) output.scrollTop = output.scrollHeight;
}

// ---- Events -----------------------------------------------------------------

function bindEvents() {
    // Only the buttons that name a view switch to it; the usage ring opens its card instead.
    document.querySelectorAll<HTMLElement>('.nav-item[data-view]').forEach((item) => item.addEventListener('click', () => setView(item.dataset.view ?? '')));
    need('#usage-ring').addEventListener('click', () => toggleUsageCard());
    need('#usage-card').addEventListener('click', (event) => {
        if (!closest(event, '[data-usage-history]')) return;
        toggleUsageCard(false);
        void openUsageHistory();
    });
    document.addEventListener('mousedown', (event) => {
        if (!need('#usage-card').hidden && !closest(event, '#usage')) toggleUsageCard(false);
    });
    document.addEventListener('keydown', (event) => {
        if (event.key === 'Escape' && !need('#usage-card').hidden) toggleUsageCard(false);
    });

    const search = need<HTMLInputElement>('#mail-search');
    search.addEventListener('input', () => {
        state.search = search.value;
        renderMailList();
        searchBodies();
    });

    need('#mail-list').addEventListener('click', (event) => {
        const item = closest(event, '.mail-item');
        if (item?.dataset.id) void selectMail(item.dataset.id);
    });

    need('#mark-all-read').addEventListener('click', async () => {
        await call('mark_all_read', { inbox: state.inbox });
        inboxMails().forEach((mail) => (mail.read = true));
        renderMailList();
    });

    need('#inbox-picker').addEventListener('click', (event) => {
        const option = closest(event, '[data-inbox]');
        if (option) return pickInbox(option.dataset.inbox ?? '*');
        if (closest(event, '[data-inbox-menu]')) {
            state.inboxMenuOpen = !state.inboxMenuOpen;
            renderInboxPicker();
        }
    });
    document.addEventListener('mousedown', (event) => {
        if (state.inboxMenuOpen && !closest(event, '#inbox-picker')) {
            state.inboxMenuOpen = false;
            renderInboxPicker();
        }
    });

    need('#clear-mails').addEventListener('click', async () => {
        const doomed = inboxMails();
        if (doomed.length === 0) return;
        const where = state.inbox === null ? '' : ` in ${escapeHtml(MailLogic.inboxLabel(state.inbox))}`;
        const result = await showDialog({
            title: state.inbox === null ? 'Delete all mail?' : `Delete the mail in ${MailLogic.inboxLabel(state.inbox)}?`,
            body: `All ${doomed.length} caught mails${where} are removed. This can't be undone.`,
            actions: [
                { label: 'Cancel', value: null },
                { label: 'Delete all', value: 'delete', className: 'button-danger' },
            ],
        });
        if (!result) return;

        await call('clear_mails', { inbox: state.inbox });
        state.mails = state.mails.filter((mail) => !MailLogic.inInbox(mail, state.inbox));
        state.selectedId = null;
        state.detail = null;
        renderMailList();
        renderMailDetail();
    });

    need('#mail-detail').addEventListener('click', (event) => {
        const target = closest<HTMLButtonElement>(event, 'button');
        if (!target) return;

        if (target.id === 'delete-mail') void deleteSelectedMail();
        if (target.id === 'release-mail') void releaseSelectedMail().catch(() => {});
        if (target.dataset.tab) {
            state.tab = target.dataset.tab;
            renderMailDetail();
        }
        if (target.dataset.scheme) {
            state.scheme = MailLogic.SCHEMES.find((scheme) => scheme.id === target.dataset.scheme)?.id ?? 'light';
            document.querySelectorAll<HTMLElement>('[data-scheme]').forEach((button) => {
                button.classList.toggle('active', button === target);
                button.setAttribute('aria-pressed', String(button === target));
            });
            renderMailBody();
        }
        if (target.dataset.device) {
            state.device = target.dataset.device;
            $('#detail-body iframe')?.setAttribute('class', `preview-frame ${state.device}`);
            document.querySelectorAll('[data-device]').forEach((button) => button.classList.toggle('active', button === target));
        }
        if (target.dataset.checkLinks) void checkLinks(target.dataset.checkLinks === 'true').catch(() => {});
        if (target.dataset.openLink) void call('open_url', { url: target.dataset.openLink });
        if (target.dataset.openAttachment) {
            void call('open_attachment', { id: state.selectedId, index: Number(target.dataset.openAttachment) });
        }
        if (target.dataset.saveAttachment) {
            void call('save_attachment', { id: state.selectedId, index: Number(target.dataset.saveAttachment) }).then(() => toast('Saved to Downloads'));
        }
    });

    need('#service-groups').addEventListener('click', (event) => {
        const target = closest(event, 'button');
        if (!target) return;

        if (target.dataset.toggle) void toggleService(target.dataset.toggle);
        if (target.dataset.install)
            call('install_service', { id: target.dataset.install })
                .then(() => toast('Installed'))
                .catch(() => {});
        if (target.dataset.logs) void openLogs(target.dataset.logs);
        if (target.dataset.env) showEnv(target.dataset.env);
        if (target.dataset.port) void changePort(target.dataset.port);
        if (target.dataset.databases) void openDatabases(target.dataset.databases);
        if (target.dataset.newBucket) void createBucket(target.dataset.newBucket).catch(() => {});
        if (target.dataset.serviceMenu) showServiceMenu(target, target.dataset.serviceMenu);
        if (target.dataset.browse) void openBrowser(target.dataset.browse);
    });

    need('#start-all').addEventListener('click', () => {
        state.services.filter(ServicesLogic.canStart).forEach((service) => void toggleService(service.id));
    });

    need('#stop-all').addEventListener('click', () => {
        state.services.filter(ServicesLogic.isOn).forEach((service) => void toggleService(service.id));
    });

    need('#log-close').addEventListener('click', closeLogs);
    need('#drawer-backdrop').addEventListener('click', closeLogs);
    need('#log-stop').addEventListener('click', () => stopLogged?.());
    need('#log-clear').addEventListener('click', async () => {
        // An agent's app and a project's action keep their output; only the drawer clears.
        if (!/^(agent|action):/.test(state.logServiceId ?? '')) await call('clear_service_logs', { id: state.logServiceId });
        need('#log-output').innerHTML = '';
    });

    document.addEventListener('click', (event) => {
        const copy = closest(event, '[data-copy]');
        if (copy) void copyText(copy.dataset.copy ?? '');
        const code = closest(event, '[data-copy-code]')?.parentElement?.querySelector('code');
        if (code) void copyText(code.textContent ?? '');
    });

    document.addEventListener('change', (event) => {
        const picked = closest<HTMLInputElement>(event, '.stack-picker > input');
        if (picked) pickStack(picked.value);
    });

    document.addEventListener('keydown', (event) => {
        const typing = ['INPUT', 'TEXTAREA'].includes(document.activeElement?.tagName ?? '');
        if (event.key === 'Escape' && state.logServiceId) closeLogs();
        if (typing || pageCovered() || state.view !== 'mail') return;

        const key = listKeyFor(event, currentShortcuts());
        if (key === 'next' || key === 'previous') {
            event.preventDefault();
            moveSelection(key === 'next' ? 1 : -1);
        }
        if (key === 'delete') void deleteSelectedMail();
        if (key === 'search') {
            event.preventDefault();
            need('#mail-search').focus();
        }
    });

    // Keep the relative times fresh.
    setInterval(renderMailList, 60_000);
}

/** How many mails Settings keeps. */
let mailsKept = Number.POSITIVE_INFINITY;

/** Take how many mails Settings keeps, and drop the older ones the store deleted. */
function takeMailsKept(limit: number): void {
    mailsKept = limit;
    if (state.mails.length <= limit) return;
    state.mails = state.mails.slice(0, limit);
    if (state.selectedId && !state.mails.some((mail) => mail.id === state.selectedId)) {
        state.selectedId = null;
        state.detail = null;
        renderMailDetail();
    }
    renderMailList();
}

async function listenToBackend() {
    await listen<MailSummary>('mail-received', ({ payload }) => {
        state.mails = [payload, ...state.mails].slice(0, mailsKept);
        state.newIds.add(payload.id);
        renderMailList();
        searchBodies();
        if (!state.detail) renderMailDetail();
        if (state.view !== 'mail') toast(`New mail: ${payload.subject}`);
    });

    await listen<MailServerStatus>('mail-server-changed', ({ payload }) => {
        state.smtp = payload;
        renderSmtp();
    });

    await listen<ServiceView>('service-changed', ({ payload }) => {
        const index = state.services.findIndex((service) => service.id === payload.id);
        if (index >= 0) state.services[index] = payload;
        renderServices();
    });

    await listen<LogLine>('service-log', ({ payload }) => appendLog(payload));
    await listen<Usage | null>('usage-changed', ({ payload }) => {
        state.usage = payload;
        renderUsage();
    });
    await listen<Spending>('spending-changed', ({ payload }) => {
        state.spending = payload;
        renderUsage();
    });
    await listen<string>('navigate', ({ payload }) => (payload === 'usage' ? showUsage() : setView(payload)));
}

/**
 * The Claude plan's session and weekly usage, and what agents spent in the last seven days:
 * a ring in the sidebar's footer (a coin when there's no plan to show), with a card for the details.
 */
function renderUsage() {
    const usage = need('#usage');
    const meters = SettingsLogic.usageMeters(state.usage, Date.now() / 1000);
    const ring = SettingsLogic.usageRing(meters);
    const { projects } = spendingNames();
    const spent = SettingsLogic.spendingSummary(state.spending, projects);
    usage.hidden = !ring && !spent;
    if (!ring && !spent) return;
    const button = need('#usage-ring');
    button.className = `nav-item usage-ring ${ring?.tone ?? ''}`;
    button.title = [
        ...meters.map((item) => `${item.label === 'Week' ? 'This week' : 'This session'}: ${item.percent}% used`),
        ...(spent ? [`Spent in the last 7 days: ${spent.total}`] : []),
    ].join('\n');
    // A circle of radius 7 is about 44 long; the filled part is the session's share.
    button.innerHTML = ring
        ? `<svg viewBox="0 0 18 18"><circle class="usage-track" cx="9" cy="9" r="7"/><circle class="usage-fill" cx="9" cy="9" r="7" stroke-dasharray="${((ring.percent / 100) * 44).toFixed(1)} 44"/></svg>`
        : `<svg class="usage-coin" viewBox="0 0 18 18"><circle cx="9" cy="9" r="7"/><path d="M11 6.5H8.2a1.3 1.3 0 0 0 0 2.6h1.6a1.3 1.3 0 0 1 0 2.6H7M9 5v1.5M9 11.7v1.3"/></svg>`;
    const plan = meters.length
        ? `<div class="usage-section"><div class="usage-card-title">Claude plan</div>${meters
              .map(
                  (item) => `
                <div class="usage-row ${item.tone}">
                    <div class="usage-text"><span>${item.label === 'Week' ? 'This week' : 'This session'}</span><span class="usage-reset">${escapeHtml(item.resetText)}</span><span class="usage-percent">${item.percent}%</span></div>
                    <div class="usage-bar"><span style="width:${item.percent}%"></span></div>
                </div>`,
              )
              .join('')}</div>`
        : '';
    // Only names and costs: the usage history has the bars and the other breakdowns.
    const projectRows = (spent?.projects ?? [])
        .map(
            (row) =>
                `<div class="spending-row"><span class="spending-name" title="${escapeHtml(row.label)}">${escapeHtml(row.label)}</span><span class="spending-cost">${escapeHtml(row.cost)}</span></div>`,
        )
        .join('');
    const more = spent?.moreProjects ? `<div class="usage-more">${spent.moreProjects} more ${spent.moreProjects === 1 ? 'project' : 'projects'} in the usage history</div>` : '';
    const spending = spent
        ? `<div class="usage-section" id="usage-spending">
               <div class="usage-card-title"><span>Spent in the last 7 days</span><span class="usage-total">${escapeHtml(spent.total)}</span></div>
               <div class="spending-group">${projectRows}${more}</div>
           </div>`
        : '';
    const history = `<button type="button" class="usage-history-link" data-usage-history>Usage history…${icons.chevron}</button>`;
    need('#usage-card').innerHTML = plan + spending + history;
}

/** Projects and providers by id, named as the user knows them, for what was spent. */
function spendingNames(): { projects: Record<string, string>; providers: Record<string, string> } {
    return {
        projects: Object.fromEntries(agentState.projects.map((project) => [project.id, projectTitle(project.name)])),
        providers: { [SettingsLogic.CLAUDE_CODE]: 'Claude Code', ...Object.fromEntries(agentState.modelGroups.map((group) => [group.provider, group.label])) },
    };
}

function toggleUsageCard(open = need('#usage-card').hidden): void {
    // Project and provider names may have changed since it was drawn.
    if (open) renderUsage();
    need('#usage-card').hidden = !open;
    need('#usage-ring').setAttribute('aria-expanded', String(open));
}

/** Open the usage card, from the menu bar; the history when there's nothing to put in the card. */
function showUsage(): void {
    if (need('#usage').hidden) void openUsageHistory();
    else toggleUsageCard(true);
}

async function init() {
    bindEvents();
    await listenToBackend();

    // Each on its own: one that fails, with its toast, leaves the rest of the window working.
    const [mails, services, smtp, usage] = await Promise.all([
        call<MailSummary[]>('list_mails').catch(() => []),
        call<ServiceView[]>('list_services').catch(() => []),
        call<MailServerStatus>('mail_server_status').catch(() => null),
        invoke<Usage | null>('claude_usage').catch(() => null),
    ]);
    state.spending = await invoke<Spending>('spending').catch(() => null);
    state.mails = mails;
    state.services = services;
    state.smtp = smtp;
    state.usage = usage;
    renderUsage();
    // Reset times count down, and a window that has reset starts again from zero.
    setInterval(renderUsage, 30_000);

    setView('agents');
    renderMailList();
    renderMailDetail();
    renderServices();
    renderSmtp();
}

// ---- Right-click menus ----------------------------------------------------------------------

ContextMenu.register('.mail-item[data-id]', (item) => {
    const mail = state.mails.find((candidate) => candidate.id === item.dataset.id);
    if (!mail) return [];
    return [
        { label: 'Open', hidden: mail.id === state.selectedId, run: () => selectMail(mail.id) },
        ContextMenu.SEPARATOR,
        { label: 'Copy Sender Address', run: () => copyText(emailAddress(mail.from)) },
        { label: 'Copy Subject', disabled: !mail.subject, run: () => copyText(mail.subject) },
        ContextMenu.SEPARATOR,
        { label: 'Mark All as Read', disabled: !inboxMails().some((candidate) => !candidate.read), run: () => need('#mark-all-read').click() },
        ContextMenu.SEPARATOR,
        { label: 'Delete', shortcut: mail.id === state.selectedId ? '⌫' : '', danger: true, run: () => deleteMail(mail.id) },
        { label: state.inbox === null ? 'Delete All Mail…' : 'Delete All Mail in This Inbox…', danger: true, run: () => need('#clear-mails').click() },
    ];
});

ContextMenu.register('.attachment', (attachment) => {
    const index = Number(attachment.querySelector<HTMLElement>('[data-open-attachment]')?.dataset.openAttachment);
    return [
        { label: 'Open', run: () => call('open_attachment', { id: state.selectedId, index }) },
        { label: 'Save to Downloads', run: () => call('save_attachment', { id: state.selectedId, index }).then(() => toast('Saved to Downloads')) },
    ];
});

/** Stop a service, wait for it to have stopped, and start it again. */
async function restartService(id: string): Promise<void> {
    await call('stop_service', { id });
    const deadline = Date.now() + 20000;
    while (serviceById(id)?.status.state !== 'stopped' && Date.now() < deadline) {
        await new Promise((resolve) => setTimeout(resolve, 200));
    }
    await call('start_service', { id });
}

/** What can be done with a service: its row's right-click menu, and the one under its More button. */
function serviceMenu(service: ServiceView): MenuEntry[] {
    const status = service.status.state;
    const busy = ['installing', 'starting', 'stopping'].includes(status);
    const running = status === 'running';
    if (!service.installed) {
        return [
            {
                label: status === 'installing' ? 'Installing…' : `Install ${service.name}`,
                disabled: status === 'installing',
                run: () => call('install_service', { id: service.id }).then(() => toast('Installed')),
            },
            { label: 'Show Progress', hidden: status !== 'installing', run: () => openLogs(service.id) },
        ];
    }
    const env = envLinesFor(service.id)
        .map(([key, value]) => `${key}=${value}`)
        .join('\n');
    return [
        { label: running || status === 'starting' ? 'Stop' : 'Start', disabled: busy && status !== 'starting', run: () => toggleService(service.id) },
        { label: 'Restart', hidden: !running, run: () => restartService(service.id) },
        ContextMenu.SEPARATOR,
        { label: 'Show Logs', run: () => openLogs(service.id) },
        { label: 'Show .env Lines', run: () => showEnv(service.id) },
        { label: 'Copy .env Lines', disabled: !env, run: () => copyText(env) },
        { label: 'Databases…', hidden: !service.can_create_database, disabled: !running, run: () => openDatabases(service.id) },
        { label: 'New Bucket…', hidden: service.kind !== 's3', disabled: !running, run: () => createBucket(service.id) },
        { label: 'Browse…', hidden: !['redis', 'mongodb'].includes(service.kind), disabled: !running, run: () => openBrowser(service.id) },
        {
            label: 'Open in TablePlus',
            hidden: !['mysql', 'postgres', 'redis', 'mongodb'].includes(service.kind),
            disabled: !running,
            run: () => call('open_database', { id: service.id }),
        },
        ContextMenu.SEPARATOR,
        { label: 'Copy Port', run: () => copyText(String(service.port)) },
        { label: 'Change Port…', disabled: running || busy, run: () => changePort(service.id) },
        { label: 'Open Data Folder', run: () => call('open_data_folder', { id: service.id }) },
        ContextMenu.SEPARATOR,
        { label: 'Start with Vixen', checked: service.autostart, run: () => call('set_service_autostart', { id: service.id, autostart: !service.autostart }) },
        ...ServicesLogic.versionChoices(service).map((choice) => ({ label: choice.label, run: () => addVersion(choice.id) })),
        { label: 'Remove…', danger: true, hidden: !ServicesLogic.isAddedVersion(service), disabled: running || busy, run: () => removeVersion(service.id) },
    ];
}

ContextMenu.register('.service-card[data-service]', (row) => {
    const service = serviceById(row.dataset.service ?? '');
    return service ? serviceMenu(service) : [];
});

ContextMenu.register('.stack-env', (block) => [{ label: 'Copy All Lines', run: () => copyText(block.querySelector<HTMLElement>('[data-copy]')?.dataset.copy ?? '') }]);

ContextMenu.register('#log-output', (output) => [
    { label: 'Copy Whole Log', disabled: !output.innerText.trim(), run: () => copyText(output.innerText) },
    { label: 'Clear Log', run: () => need('#log-clear').click() },
]);

ContextMenu.register<HTMLTableRowElement>('.headers-table tr', (row) => {
    const [name = '', value = ''] = [...row.cells].map((cell) => cell.innerText);
    return [
        { label: `Copy ${name}`, run: () => copyText(value) },
        { label: 'Copy Header Line', run: () => copyText(`${name}: ${value}`) },
    ];
});

ContextMenu.register('.code-view', (view) => [{ label: 'Copy All', run: () => copyText(view.innerText) }]);

export type { Choice, DialogResult };
export {
    $,
    pageCovered,
    appendLog,
    call,
    closest,
    choiceMenuHtml,
    copyText,
    escapeHtml,
    init,
    invoke,
    listen,
    need,
    openLogDrawer,
    redrawKeepingTyped,
    relativeTime,
    renderSmtp,
    setView,
    showDialog,
    showLogState,
    shownLog,
    spendingNames,
    stackEnvHtml,
    state,
    takeMailsKept,
    toast,
};
