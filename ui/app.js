import { ContextMenu } from './context-menu.js';
import * as EnvLogic from './env-logic.js';
import * as SettingsLogic from './settings-logic.js';
import { renderSettingsMail } from './settings.js';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const state = {
    view: 'mail',
    mails: [],
    newIds: new Set(),
    selectedId: null,
    detail: null,
    tab: 'html',
    device: 'desktop',
    search: '',
    services: [],
    smtp: null,
    logServiceId: null,
};

const $ = (selector) => document.querySelector(selector);

const escapeHtml = (value) => String(value ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);

const icons = {
    mail: '<svg viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="3"/><path d="m4 7 8 6 8-6"/></svg>',
    paperclip: '<svg viewBox="0 0 24 24"><path d="m21 11-8.6 8.6a5 5 0 0 1-7-7l8.5-8.5a3.3 3.3 0 0 1 4.7 4.7l-8.5 8.5a1.7 1.7 0 0 1-2.4-2.4l7.9-7.9"/></svg>',
    trash: '<svg viewBox="0 0 24 24"><path d="M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/></svg>',
    eye: '<svg viewBox="0 0 24 24"><path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12Z"/><circle cx="12" cy="12" r="3"/></svg>',
    download: '<svg viewBox="0 0 24 24"><path d="M12 4v11m0 0-4-4m4 4 4-4M5 20h14"/></svg>',
    desktop: '<svg viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/></svg>',
    tablet: '<svg viewBox="0 0 24 24"><rect x="5" y="3" width="14" height="18" rx="2"/><path d="M11 18h2"/></svg>',
    mobile: '<svg viewBox="0 0 24 24"><rect x="7" y="3" width="10" height="18" rx="2"/><path d="M11 18h2"/></svg>',
    copy: '<svg viewBox="0 0 24 24"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h9"/></svg>',
    logs: '<svg viewBox="0 0 24 24"><path d="M4 6h16M4 12h10M4 18h13"/></svg>',
    folder: '<svg viewBox="0 0 24 24"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/></svg>',
    plus: '<svg viewBox="0 0 24 24"><path d="M12 5v14M5 12h14"/></svg>',
    code: '<svg viewBox="0 0 24 24"><path d="m8 8-4 4 4 4M16 8l4 4-4 4"/></svg>',
    redis: '<svg viewBox="0 0 24 24"><path d="m12 3 9 4.5-9 4.5-9-4.5Z"/><path d="m3 12 9 4.5 9-4.5"/><path d="m3 16.5 9 4.5 9-4.5"/></svg>',
    mysql: '<svg viewBox="0 0 24 24"><ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6"/><path d="M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"/></svg>',
    postgres:
        '<svg viewBox="0 0 24 24"><path d="M12 3c-4.5 0-7 2.6-7 6.3 0 2.6 1 4.5 2 6 .9 1.4 1 3.4 1 4.7 0 .6.6 1 1.2.8 1.4-.5 1.8-2 1.8-3.3"/><path d="M12 3c4.5 0 7 2.6 7 6.3 0 2.6-1 4.5-2 6-.9 1.4-1 3.4-1 4.7 0 .6-.6 1-1.2.8-1.4-.5-1.8-2-1.8-3.3"/><circle cx="9.5" cy="9" r=".8"/><circle cx="14.5" cy="9" r=".8"/><path d="M10 13.5c1.2.8 2.8.8 4 0"/></svg>',
    meilisearch: '<svg viewBox="0 0 24 24"><circle cx="11" cy="11" r="6.5"/><path d="m20 20-4.4-4.4"/><path d="M8.5 11h5"/></svg>',
};

const serviceColors = {
    redis: 'linear-gradient(135deg, #ff5a4a, #c9271c)',
    mysql: 'linear-gradient(135deg, #2b9bb8, #00617a)',
    postgres: 'linear-gradient(135deg, #5a8fd0, #2c5b91)',
    meilisearch: 'linear-gradient(135deg, #ff7eb3, #e2387f)',
};

const avatarColors = ['#5b47e0', '#e2387f', '#0ea5e9', '#16a34a', '#d97706', '#9333ea', '#0d9488', '#dc2626'];

// ---- Helpers ----------------------------------------------------------------

async function call(command, args = {}) {
    try {
        return await invoke(command, args);
    } catch (error) {
        toast(String(error), 'error');
        throw error;
    }
}

function toast(message, kind = 'success') {
    const element = document.createElement('div');
    element.className = `toast ${kind}`;
    element.innerHTML = `<span class="dot"></span><span>${escapeHtml(message)}</span>`;
    $('#toasts').appendChild(element);

    setTimeout(
        () => {
            element.classList.add('leaving');
            setTimeout(() => element.remove(), 220);
        },
        kind === 'error' ? 6000 : 3000,
    );
}

async function copyText(text) {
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
    toast('Copied to clipboard');
}

function envBlock(lines) {
    const text = lines.map(([key, value]) => `${key}=${value}`).join('\n');
    const rows = lines.map(([key, value]) => `<div><span class="env-key">${escapeHtml(key)}</span>=<span class="env-value">${escapeHtml(value)}</span></div>`).join('');

    return `<div class="env-block">${rows}<button class="icon-button env-copy" title="Copy" data-copy="${escapeHtml(text)}">${icons.copy}</button></div>`;
}

/** The stack the user last picked for .env lines: Laravel, Rails, Django, … */
function currentStack() {
    return EnvLogic.stackOf(localStorage.getItem('vixen.stack')).id;
}

function mailEnvLines() {
    return EnvLogic.mailLines(currentStack(), state.smtp?.port ?? 2525);
}

/** `.env` lines for 'mail' or a service id, in the stack picked. */
function envLinesFor(source) {
    if (source === 'mail') return mailEnvLines();
    const service = serviceById(source);
    return service ? EnvLogic.serviceLines(currentStack(), service.id, service.port) : [];
}

/** A stack picker over the `.env` lines for 'mail' or a service; every one on screen follows the pick. */
function stackEnvHtml(source) {
    const stack = currentStack();
    const chips = EnvLogic.STACKS.map(
        (choice) => `<button type="button" class="stack-chip ${choice.id === stack ? 'selected' : ''}" data-stack="${choice.id}">${escapeHtml(choice.label)}</button>`,
    ).join('');
    return `<div class="stack-env" data-stack-env="${escapeHtml(source)}"><div class="stack-picker">${chips}</div>${envBlock(envLinesFor(source))}</div>`;
}

function pickStack(stack) {
    localStorage.setItem('vixen.stack', stack);
    document.querySelectorAll('[data-stack-env]').forEach((element) => (element.outerHTML = stackEnvHtml(element.dataset.stackEnv)));
}

/**
 * A dropdown with grouped options. `toggle` and `option` are the data attributes the caller
 * listens for: `data-${toggle}` opens it, `data-${option}="value"` picks a value.
 */
function choiceMenuHtml({ toggle, option, value, label, groups, open, className = '', align = 'right' }) {
    const chevron = '<svg viewBox="0 0 24 24"><path d="m7 10 5 5 5-5"/></svg>';
    const check = '<svg viewBox="0 0 24 24"><path d="m5 12 5 5L20 7"/></svg>';
    const menu = groups
        .map(
            (group) => `
                ${groups.length > 1 ? `<div class="dropdown-group">${escapeHtml(group.label)}</div>` : ''}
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
            <button type="button" class="dropdown-button" data-${toggle}="1" aria-haspopup="listbox" aria-expanded="${open}">
                <span class="dropdown-button-label">${escapeHtml(label)}</span>${chevron}
            </button>
            ${open ? `<div class="dropdown-menu dropdown-menu-${align}" role="listbox">${menu}</div>` : ''}
        </div>`;
}

/** The bare address in "Name <address>". */
function emailAddress(address) {
    return /<(.+)>$/.exec(address ?? '')?.[1] ?? address ?? '';
}

function displayName(address) {
    const match = /^(.*?)\s*<(.+)>$/.exec(address ?? '');
    return match ? match[1] || match[2] : address || 'Unknown sender';
}

function initials(address) {
    const name = displayName(address).replace(/@.*/, '');
    const parts = name.split(/[\s._-]+/).filter(Boolean);
    return ((parts[0]?.[0] ?? '?') + (parts[1]?.[0] ?? '')).toUpperCase();
}

function colorFor(text) {
    let hash = 0;
    for (const char of text ?? '') {
        hash = (hash * 31 + char.charCodeAt(0)) | 0;
    }
    return avatarColors[Math.abs(hash) % avatarColors.length];
}

function relativeTime(iso) {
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

function fullDate(iso) {
    return new Date(iso).toLocaleString([], { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit', second: '2-digit' });
}

function fileSize(bytes) {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

function extension(name) {
    const match = /\.([a-z0-9]{1,4})$/i.exec(name);
    return match ? match[1] : 'file';
}

// ---- Dialog -----------------------------------------------------------------

function showDialog({ title, body, input, actions }) {
    return new Promise((resolve) => {
        const dialog = $('#dialog');
        $('#dialog-title').textContent = title;
        $('#dialog-body').innerHTML = body ?? '';

        let field = null;
        if (input) {
            // multiline: a few rows; Enter still confirms, Shift+Enter adds a line.
            const { multiline, ...props } = input;
            field = document.createElement(multiline ? 'textarea' : 'input');
            field.className = multiline ? 'input dialog-textarea' : 'input';
            if (multiline) field.rows = 4;
            Object.assign(field, props);
            $('#dialog-body').appendChild(field);
        }

        const close = (value) => {
            dialog.hidden = true;
            document.removeEventListener('keydown', onKey);
            resolve(value);
        };
        const onKey = (event) => {
            if (event.key === 'Escape') close(null);
            // Enter confirms, except in a dialog's own text areas, where it starts a new line.
            const ownTextarea = event.target.tagName === 'TEXTAREA' && event.target !== field;
            if (event.key === 'Enter' && !ownTextarea && !(event.shiftKey && field?.tagName === 'TEXTAREA')) {
                event.preventDefault();
                close({ action: actions.at(-1).value, value: field?.value });
            }
        };

        $('#dialog-actions').innerHTML = '';
        for (const action of actions) {
            const button = document.createElement('button');
            button.className = `button ${action.className ?? ''}`;
            button.textContent = action.label;
            button.onclick = () => close(action.value === null ? null : { action: action.value, value: field?.value });
            $('#dialog-actions').appendChild(button);
        }

        dialog.hidden = false;
        document.addEventListener('keydown', onKey);
        (field ?? $('#dialog-actions').lastElementChild).focus();
        field?.select();
    });
}

// ---- Navigation -------------------------------------------------------------

function setView(view) {
    state.view = view;
    document.querySelectorAll('.nav-item').forEach((item) => item.classList.toggle('active', item.dataset.view === view));
    document.querySelectorAll('.view').forEach((section) => section.classList.toggle('active', section.id === `view-${view}`));
}

function renderCounts() {
    const unread = state.mails.filter((mail) => !mail.read).length;
    const mailCount = $('#nav-mail-count');
    mailCount.hidden = unread === 0;
    mailCount.textContent = SettingsLogic.badgeText(unread);

    const running = state.services.filter((service) => service.status.state === 'running').length;
    const servicesCount = $('#nav-services-count');
    servicesCount.hidden = running === 0;
    servicesCount.textContent = SettingsLogic.badgeText(running);

    const total = state.mails.length;
    $('#mail-subtitle').textContent = total === 0 ? '' : unread > 0 ? `${unread} unread` : `${total} ${total === 1 ? 'mail' : 'mails'}`;
}

// ---- Mail -------------------------------------------------------------------

function filteredMails() {
    const query = state.search.trim().toLowerCase();
    if (!query) return state.mails;

    return state.mails.filter((mail) => [mail.from, mail.subject, mail.preview, ...mail.to].some((field) => field?.toLowerCase().includes(query)));
}

function renderMailList() {
    const list = $('#mail-list');
    const mails = filteredMails();

    if (state.mails.length === 0) {
        list.innerHTML = '<div class="list-empty">No mail yet</div>';
    } else if (mails.length === 0) {
        list.innerHTML = '<div class="list-empty">No mail matches your search</div>';
    } else {
        list.innerHTML = mails
            .map((mail) => {
                const classes = ['mail-item', mail.read ? '' : 'unread', mail.id === state.selectedId ? 'selected' : '', state.newIds.has(mail.id) ? 'new' : ''].join(' ');
                return `
                    <button class="${classes}" data-id="${escapeHtml(mail.id)}">
                        ${mail.read ? '' : '<span class="mail-item-unread"></span>'}
                        <div class="mail-item-top">
                            <span class="mail-item-from">${escapeHtml(displayName(mail.from))}</span>
                            <span class="mail-item-meta">${mail.has_attachments ? icons.paperclip : ''}${escapeHtml(relativeTime(mail.received_at))}</span>
                        </div>
                        <div class="mail-item-subject">${escapeHtml(mail.subject)}</div>
                        <div class="mail-item-to">To ${escapeHtml(mail.to.map(displayName).join(', '))}</div>
                        <div class="mail-item-preview">${escapeHtml(mail.preview)}</div>
                    </button>`;
            })
            .join('');
    }

    state.newIds.clear();
    renderCounts();
}

function renderMailDetail() {
    const container = $('#mail-detail');
    const detail = state.detail;

    if (!detail) {
        const noMail = state.mails.length === 0;
        container.innerHTML = `
            <div class="empty" data-tauri-drag-region>
                <div class="empty-icon">${icons.mail}</div>
                <div class="empty-title">${noMail ? 'Waiting for mail' : 'No mail selected'}</div>
                <div>${noMail ? 'Point your app at Vixen and every mail it sends shows up here.' : 'Choose a mail from the list to read it.'}</div>
                ${noMail ? stackEnvHtml('mail') : ''}
            </div>`;
        return;
    }

    const mail = detail.summary;
    const recipients = [`To ${mail.to.join(', ')}`];
    if (detail.cc.length) recipients.push(`Cc ${detail.cc.join(', ')}`);
    const bcc = mail.envelope_to.filter((address) => !mail.to.some((to) => to.includes(address)) && !detail.cc.some((cc) => cc.includes(address)));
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

    const tab = (id, label, disabled = false) => `<button data-tab="${id}" class="${state.tab === id ? 'active' : ''}" ${disabled ? 'disabled' : ''}>${label}</button>`;
    const device = (id) => `<button data-device="${id}" title="${id}" class="${state.device === id ? 'active' : ''}">${icons[id]}</button>`;

    container.innerHTML = `
        <div class="detail-header" data-tauri-drag-region>
            <div class="detail-actions">
                <button class="icon-button danger" id="delete-mail" title="Delete (⌫)">${icons.trash}</button>
            </div>
            <h2 class="detail-subject">${escapeHtml(mail.subject)}</h2>
            <div class="detail-people">
                <div class="avatar" style="background:${colorFor(mail.from)}">${escapeHtml(initials(mail.from))}</div>
                <div>
                    <div class="detail-from">${escapeHtml(mail.from || 'Unknown sender')}</div>
                    <div class="detail-recipients">${recipients.map(escapeHtml).join('<br>')}</div>
                </div>
                <div class="detail-date">${escapeHtml(fullDate(mail.received_at))}<br>${fileSize(mail.size)}</div>
            </div>
            ${attachments ? `<div class="attachments">${attachments}</div>` : ''}
        </div>
        <div class="detail-tabs">
            <div class="segmented">
                ${tab('html', 'HTML', !detail.html)}
                ${tab('text', 'Text', !detail.text)}
                ${tab('source', 'Source')}
                ${tab('headers', 'Headers')}
            </div>
            <div class="segmented" ${state.tab === 'html' ? '' : 'hidden'}>
                ${device('desktop')}${device('tablet')}${device('mobile')}
            </div>
        </div>
        <div class="detail-body" id="detail-body"></div>`;

    renderMailBody();
}

function renderMailBody() {
    const body = $('#detail-body');
    const detail = state.detail;
    if (!body || !detail) return;

    if (state.tab === 'html' && detail.html) {
        body.innerHTML = `<div class="preview-stage" style="height:100%"><iframe class="preview-frame ${state.device}" sandbox="allow-same-origin" style="height:100%"></iframe></div>`;
        const frame = body.querySelector('iframe');
        frame.addEventListener('load', () => {
            // Links open in the browser instead of inside the preview.
            frame.contentDocument?.addEventListener('click', (event) => {
                const link = event.target.closest?.('a[href]');
                if (!link) return;
                event.preventDefault();
                call('open_url', { url: link.href }).catch(() => {});
            });
            // The preview is its own page, so it gets Vixen's menu too: links and selected text.
            frame.contentDocument?.addEventListener('contextmenu', (event) => {
                if (event.altKey) return;
                event.preventDefault();
                const box = frame.getBoundingClientRect();
                const selection = frame.contentWindow.getSelection()?.toString() ?? '';
                const link = event.target.closest?.('a[href]');
                ContextMenu.open(box.left + event.clientX, box.top + event.clientY, ContextMenu.join(ContextMenu.linkAndSelectionItems(link, selection.trim() ? selection : '')));
            });
            frame.contentDocument?.addEventListener('mousedown', () => ContextMenu.close());
        });
        frame.srcdoc = detail.html;
    } else if (state.tab === 'headers') {
        const rows = detail.headers.map(([name, value]) => `<tr><td>${escapeHtml(name)}</td><td>${escapeHtml(value)}</td></tr>`).join('');
        body.innerHTML = `<table class="headers-table">${rows}</table>`;
    } else {
        const content = state.tab === 'source' ? detail.source : (detail.text ?? '');
        body.innerHTML = `<pre class="code-view">${escapeHtml(content)}</pre>`;
    }
}

async function selectMail(id) {
    state.selectedId = id;
    renderMailList();

    const detail = await call('get_mail', { id });
    if (state.selectedId !== id) return;

    state.detail = detail;
    if (state.tab === 'html' && !detail.html) state.tab = 'text';
    if (state.tab === 'text' && !detail.text) state.tab = detail.html ? 'html' : 'source';

    const summary = state.mails.find((mail) => mail.id === id);
    if (summary) summary.read = true;

    renderMailList();
    renderMailDetail();
}

async function deleteSelectedMail() {
    if (state.selectedId) await deleteMail(state.selectedId);
}

/** Delete a mail; deleting the open one moves on to the next. */
async function deleteMail(id) {
    if (id !== state.selectedId) {
        await call('delete_mail', { id });
        state.mails = state.mails.filter((mail) => mail.id !== id);
        renderMailList();
        return;
    }

    const visible = filteredMails();
    const index = visible.findIndex((mail) => mail.id === state.selectedId);
    const next = visible[index + 1] ?? visible[index - 1];

    await call('delete_mail', { id: state.selectedId });
    state.mails = state.mails.filter((mail) => mail.id !== state.selectedId);
    state.selectedId = null;
    state.detail = null;

    if (next) {
        void selectMail(next.id);
    } else {
        renderMailList();
        renderMailDetail();
    }
}

function moveSelection(step) {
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
    const alert = $('#nav-mail-alert');
    alert.hidden = status.tone !== 'error';
    alert.title = status.detail;
    renderSettingsMail();
    if (!state.detail) renderMailDetail();
}

// ---- Services ---------------------------------------------------------------

const statusLabels = {
    not_installed: 'Not installed',
    installing: 'Installing…',
    stopped: 'Stopped',
    starting: 'Starting…',
    running: 'Running',
    stopping: 'Stopping…',
    error: 'Error',
};

function renderServices() {
    const grid = $('#service-grid');
    grid.innerHTML = state.services.map(serviceCard).join('');

    const running = state.services.filter((service) => service.status.state === 'running').length;
    $('#services-subtitle').textContent = `${running} of ${state.services.length} running · installed with Homebrew`;
    renderCounts();
}

function serviceCard(service) {
    const status = service.status.state;
    const busy = ['installing', 'starting', 'stopping'].includes(status);
    const on = status === 'running' || status === 'starting';
    const pillClass = status === 'running' ? 'running' : busy ? 'busy' : status === 'error' ? 'error' : '';
    const portLocked = on || status === 'stopping';

    const footer = service.installed
        ? `
            <label class="checkbox"><input type="checkbox" data-autostart="${service.id}" ${service.autostart ? 'checked' : ''}> Start with Vixen</label>
            ${service.can_create_database ? `<button class="button button-ghost" data-create-db="${service.id}" ${status === 'running' ? '' : 'disabled'}>${icons.plus} Database</button>` : ''}
            <button class="button button-ghost" data-env="${service.id}">${icons.code} .env</button>
            <button class="button button-ghost" data-logs="${service.id}">${icons.logs} Logs</button>
            <button class="icon-button" data-folder="${service.id}" title="Open data folder">${icons.folder}</button>`
        : `
            <span class="install-hint">Installs <code>${escapeHtml(service.formula)}</code> with Homebrew</span>
            ${status === 'installing' ? `<button class="button button-ghost" data-logs="${service.id}">${icons.logs} Progress</button>` : ''}
            <button class="button button-primary" data-install="${service.id}" ${status === 'installing' ? 'disabled' : ''}>${status === 'installing' ? 'Installing…' : 'Install'}</button>`;

    return `
        <article class="service-card ${status === 'running' ? 'running' : ''}" data-service="${service.id}">
            <div class="service-main">
                <div class="service-icon" style="background:${serviceColors[service.id]}">${icons[service.id]}</div>
                <div class="service-info">
                    <div class="service-name">${escapeHtml(service.name)} ${service.version ? `<span class="version">${escapeHtml(service.version)}</span>` : ''}</div>
                    <div class="service-description">${escapeHtml(service.description)}</div>
                </div>
                <span class="status-pill ${pillClass}"><span class="dot"></span>${statusLabels[status]}</span>
                <button class="switch ${on ? 'on' : ''} ${busy ? 'busy' : ''}" data-toggle="${service.id}" title="${on ? 'Stop' : 'Start'}"
                    ${!service.installed || status === 'installing' || status === 'stopping' ? 'disabled' : ''}></button>
            </div>
            ${status === 'error' ? `<div class="service-error">${escapeHtml(service.status.message)}</div>` : ''}
            <div class="service-meta">
                <span>Port <button class="port-button" data-port="${service.id}" ${portLocked ? 'disabled title="Stop the service to change its port"' : 'title="Change port"'}><strong>${service.port}</strong></button></span>
                <span>Host <strong>127.0.0.1</strong></span>
            </div>
            <div class="service-footer">${footer}</div>
        </article>`;
}

function serviceById(id) {
    return state.services.find((service) => service.id === id);
}

async function toggleService(id) {
    const service = serviceById(id);
    const running = ['running', 'starting'].includes(service.status.state);

    try {
        await call(running ? 'stop_service' : 'start_service', { id });
    } catch {
        // The error toast is already shown.
    }
}

async function changePort(id) {
    const service = serviceById(id);
    const result = await showDialog({
        title: `${service.name} port`,
        body: 'Pick the port this service listens on.',
        input: { type: 'number', min: 1024, max: 65535, value: service.port },
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Save', value: 'save', className: 'button-primary' },
        ],
    });
    if (!result) return;

    await call('set_service_port', { id, port: Number(result.value) });
}

async function createDatabase(id) {
    const service = serviceById(id);
    const result = await showDialog({
        title: `New ${service.name} database`,
        body: 'Letters, numbers and underscores.',
        input: { placeholder: 'my_app', spellcheck: false },
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Create', value: 'create', className: 'button-primary' },
        ],
    });
    if (!result?.value) return;

    const message = await call('create_database', { id, name: result.value.trim() });
    toast(message);
}

function showEnv(id) {
    const service = serviceById(id);
    void showDialog({
        title: `${service.name} in your app`,
        body: `<p>Add these lines to your project's <code>.env</code>:</p>${stackEnvHtml(service.id)}`,
        actions: [{ label: 'Done', value: 'done', className: 'button-primary' }],
    });
}

// ---- Logs -------------------------------------------------------------------

function logLineHtml(line) {
    const className = /^[▶■✓$]/.test(line) ? 'log-mark' : /^✕|\b(ERROR|FATAL|PANIC|Error:)\b/.test(line) ? 'log-error' : '';
    return className ? `<span class="${className}">${escapeHtml(line)}</span>\n` : `${escapeHtml(line)}\n`;
}

async function openLogs(id) {
    const service = serviceById(id);
    const lines = await call('service_logs', { id });
    openLogDrawer({ key: id, title: `${service.name} log`, subtitle: service.data_dir, lines, empty: 'Nothing logged yet. Start the service to see its output.' });
}

/** Show lines in the log drawer; `appendLog` adds to it while `key` is what it shows. */
function openLogDrawer({ key, title, subtitle, lines, empty }) {
    state.logServiceId = key;
    $('#log-title').textContent = title;
    $('#log-subtitle').textContent = subtitle;
    $('#log-output').innerHTML = lines.length ? lines.map(logLineHtml).join('') : `<span class="log-empty">${escapeHtml(empty)}</span>`;

    $('#drawer-backdrop').hidden = false;
    $('#log-drawer').classList.add('open');
    $('#log-drawer').setAttribute('aria-hidden', 'false');
    requestAnimationFrame(() => ($('#log-output').scrollTop = $('#log-output').scrollHeight));
}

function closeLogs() {
    state.logServiceId = null;
    $('#drawer-backdrop').hidden = true;
    $('#log-drawer').classList.remove('open');
    $('#log-drawer').setAttribute('aria-hidden', 'true');
}

function appendLog({ id, line }) {
    if (state.logServiceId !== id) return;

    const output = $('#log-output');
    output.querySelector('.log-empty')?.remove();
    const atBottom = output.scrollHeight - output.scrollTop - output.clientHeight < 40;
    output.insertAdjacentHTML('beforeend', logLineHtml(line));
    if (atBottom) output.scrollTop = output.scrollHeight;
}

// ---- Events -----------------------------------------------------------------

function bindEvents() {
    document.querySelectorAll('.nav-item').forEach((item) => item.addEventListener('click', () => setView(item.dataset.view)));
    $('#usage-ring').addEventListener('click', () => toggleUsageCard());
    document.addEventListener('mousedown', (event) => {
        if (!$('#usage-card').hidden && !event.target.closest('#usage')) toggleUsageCard(false);
    });
    document.addEventListener('keydown', (event) => {
        if (event.key === 'Escape' && !$('#usage-card').hidden) toggleUsageCard(false);
    });

    $('#mail-search').addEventListener('input', (event) => {
        state.search = event.target.value;
        renderMailList();
    });

    $('#mail-list').addEventListener('click', (event) => {
        const item = event.target.closest('.mail-item');
        if (item) void selectMail(item.dataset.id);
    });

    $('#mark-all-read').addEventListener('click', async () => {
        await call('mark_all_read');
        state.mails.forEach((mail) => (mail.read = true));
        renderMailList();
    });

    $('#clear-mails').addEventListener('click', async () => {
        if (state.mails.length === 0) return;
        const result = await showDialog({
            title: 'Delete all mail?',
            body: `All ${state.mails.length} caught mails are removed. This can't be undone.`,
            actions: [
                { label: 'Cancel', value: null },
                { label: 'Delete all', value: 'delete', className: 'button-danger' },
            ],
        });
        if (!result) return;

        await call('clear_mails');
        state.mails = [];
        state.selectedId = null;
        state.detail = null;
        renderMailList();
        renderMailDetail();
    });

    $('#mail-detail').addEventListener('click', (event) => {
        const target = event.target.closest('button');
        if (!target) return;

        if (target.id === 'delete-mail') void deleteSelectedMail();
        if (target.dataset.tab) {
            state.tab = target.dataset.tab;
            renderMailDetail();
        }
        if (target.dataset.device) {
            state.device = target.dataset.device;
            $('#detail-body iframe')?.setAttribute('class', `preview-frame ${state.device}`);
            document.querySelectorAll('[data-device]').forEach((button) => button.classList.toggle('active', button === target));
        }
        if (target.dataset.openAttachment) {
            void call('open_attachment', { id: state.selectedId, index: Number(target.dataset.openAttachment) });
        }
        if (target.dataset.saveAttachment) {
            void call('save_attachment', { id: state.selectedId, index: Number(target.dataset.saveAttachment) }).then(() => toast('Saved to Downloads'));
        }
    });

    $('#service-grid').addEventListener('click', (event) => {
        const target = event.target.closest('button');
        if (!target) return;

        if (target.dataset.toggle) void toggleService(target.dataset.toggle);
        if (target.dataset.install)
            call('install_service', { id: target.dataset.install })
                .then(() => toast('Installed'))
                .catch(() => {});
        if (target.dataset.logs) void openLogs(target.dataset.logs);
        if (target.dataset.env) showEnv(target.dataset.env);
        if (target.dataset.port) void changePort(target.dataset.port);
        if (target.dataset.createDb) void createDatabase(target.dataset.createDb);
        if (target.dataset.folder) void call('open_data_folder', { id: target.dataset.folder });
    });

    $('#service-grid').addEventListener('change', (event) => {
        const id = event.target.dataset.autostart;
        if (id) void call('set_service_autostart', { id, autostart: event.target.checked });
    });

    $('#start-all').addEventListener('click', () => {
        state.services.filter((service) => service.installed && ['stopped', 'error'].includes(service.status.state)).forEach((service) => toggleService(service.id));
    });

    $('#stop-all').addEventListener('click', () => {
        state.services.filter((service) => ['running', 'starting'].includes(service.status.state)).forEach((service) => toggleService(service.id));
    });

    $('#log-close').addEventListener('click', closeLogs);
    $('#drawer-backdrop').addEventListener('click', closeLogs);
    $('#log-clear').addEventListener('click', async () => {
        // An agent's app keeps its output; only the drawer clears.
        if (!state.logServiceId?.startsWith('agent:')) await call('clear_service_logs', { id: state.logServiceId });
        $('#log-output').innerHTML = '';
    });

    document.addEventListener('click', (event) => {
        const copy = event.target.closest('[data-copy]');
        if (copy) void copyText(copy.dataset.copy);
        const stack = event.target.closest('[data-stack]');
        if (stack) pickStack(stack.dataset.stack);
    });

    document.addEventListener('keydown', (event) => {
        const typing = ['INPUT', 'TEXTAREA'].includes(document.activeElement?.tagName);
        if (event.key === 'Escape' && state.logServiceId) closeLogs();
        if (typing || !$('#dialog').hidden || state.view !== 'mail') return;

        if (event.key === 'ArrowDown' || event.key === 'j') {
            event.preventDefault();
            moveSelection(1);
        }
        if (event.key === 'ArrowUp' || event.key === 'k') {
            event.preventDefault();
            moveSelection(-1);
        }
        if (event.key === 'Backspace' || event.key === 'Delete') void deleteSelectedMail();
        if (event.key === '/' || (event.metaKey && event.key === 'f')) {
            event.preventDefault();
            $('#mail-search').focus();
        }
    });

    // Keep the relative times fresh.
    setInterval(renderMailList, 60_000);
}

async function listenToBackend() {
    await listen('mail-received', ({ payload }) => {
        state.mails.unshift(payload);
        state.newIds.add(payload.id);
        renderMailList();
        if (!state.detail) renderMailDetail();
        if (state.view !== 'mail') toast(`New mail: ${payload.subject}`);
    });

    await listen('mail-server-changed', ({ payload }) => {
        state.smtp = payload;
        renderSmtp();
    });

    await listen('service-changed', ({ payload }) => {
        const index = state.services.findIndex((service) => service.id === payload.id);
        if (index >= 0) state.services[index] = payload;
        renderServices();
    });

    await listen('service-log', ({ payload }) => appendLog(payload));
    await listen('usage-changed', ({ payload }) => {
        state.usage = payload;
        renderUsage();
    });
    await listen('navigate', ({ payload }) => setView(payload));
}

/** The Claude plan's session and weekly usage: a ring in the sidebar's footer, with a card for the details. */
function renderUsage() {
    const usage = $('#usage');
    if (!usage) return;
    const meters = SettingsLogic.usageMeters(state.usage, Date.now() / 1000);
    const ring = SettingsLogic.usageRing(meters);
    usage.hidden = !ring;
    if (!ring) return;
    // A circle of radius 7 is about 44 long; the filled part is the session's share.
    const filled = (ring.percent / 100) * 44;
    const button = $('#usage-ring');
    button.className = `nav-item usage-ring ${ring.tone}`;
    button.title = meters.map((item) => `${item.label === 'Week' ? 'This week' : 'This session'}: ${item.percent}% used`).join('\n');
    button.innerHTML = `<svg viewBox="0 0 18 18"><circle class="usage-track" cx="9" cy="9" r="7"/><circle class="usage-fill" cx="9" cy="9" r="7" stroke-dasharray="${filled.toFixed(1)} 44"/></svg>`;
    $('#usage-card').innerHTML =
        `<div class="usage-card-title">Claude plan</div>` +
        meters
            .map(
                (item) => `
                <div class="usage-row ${item.tone}">
                    <div class="usage-text"><span>${item.label === 'Week' ? 'This week' : 'This session'}</span><span>${item.percent}%</span></div>
                    <div class="usage-bar"><span style="width:${item.percent}%"></span></div>
                    <div class="usage-reset">${escapeHtml(item.resetText)}</div>
                </div>`,
            )
            .join('') +
        '<div class="usage-note">Updated whenever an agent runs on Claude Code.</div>';
}

function toggleUsageCard(open = $('#usage-card').hidden) {
    $('#usage-card').hidden = !open;
    $('#usage-ring').setAttribute('aria-expanded', String(open));
}

async function init() {
    bindEvents();
    await listenToBackend();

    const [mails, services, smtp, usage] = await Promise.all([invoke('list_mails'), invoke('list_services'), invoke('mail_server_status'), invoke('claude_usage')]);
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
        { label: 'Mark All as Read', disabled: !state.mails.some((candidate) => !candidate.read), run: () => $('#mark-all-read').click() },
        ContextMenu.SEPARATOR,
        { label: 'Delete', shortcut: mail.id === state.selectedId ? '⌫' : '', danger: true, run: () => deleteMail(mail.id) },
        { label: 'Delete All Mail…', danger: true, run: () => $('#clear-mails').click() },
    ];
});

ContextMenu.register('.attachment', (attachment) => {
    const index = Number(attachment.querySelector('[data-open-attachment]')?.dataset.openAttachment);
    return [
        { label: 'Open', run: () => call('open_attachment', { id: state.selectedId, index }) },
        { label: 'Save to Downloads', run: () => call('save_attachment', { id: state.selectedId, index }).then(() => toast('Saved to Downloads')) },
    ];
});

/** Stop a service, wait for it to have stopped, and start it again. */
async function restartService(id) {
    await call('stop_service', { id });
    const deadline = Date.now() + 20000;
    while (serviceById(id)?.status.state !== 'stopped' && Date.now() < deadline) {
        await new Promise((resolve) => setTimeout(resolve, 200));
    }
    await call('start_service', { id });
}

ContextMenu.register('.service-card[data-service]', (card) => {
    const service = serviceById(card.dataset.service);
    if (!service) return [];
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
        { label: 'New Database…', hidden: !service.can_create_database, disabled: !running, run: () => createDatabase(service.id) },
        ContextMenu.SEPARATOR,
        { label: 'Copy Port', run: () => copyText(String(service.port)) },
        { label: 'Change Port…', disabled: running || busy, run: () => changePort(service.id) },
        { label: 'Open Data Folder', run: () => call('open_data_folder', { id: service.id }) },
        ContextMenu.SEPARATOR,
        { label: service.autostart ? "Don't Start with Vixen" : 'Start with Vixen', run: () => call('set_service_autostart', { id: service.id, autostart: !service.autostart }) },
    ];
});

ContextMenu.register('.env-block', (block) => [{ label: 'Copy All Lines', run: () => copyText(block.querySelector('[data-copy]').dataset.copy) }]);

ContextMenu.register('#log-output', (output) => [
    { label: 'Copy Whole Log', disabled: !output.innerText.trim(), run: () => copyText(output.innerText) },
    { label: 'Clear Log', run: () => $('#log-clear').click() },
]);

ContextMenu.register('.headers-table tr', (row) => {
    const [name, value] = [...row.cells].map((cell) => cell.innerText);
    return [
        { label: `Copy ${name}`, run: () => copyText(value) },
        { label: 'Copy Header Line', run: () => copyText(`${name}: ${value}`) },
    ];
});

ContextMenu.register('.code-view', (view) => [{ label: 'Copy All', run: () => copyText(view.innerText) }]);

export { $, appendLog, call, choiceMenuHtml, copyText, escapeHtml, init, invoke, listen, openLogDrawer, relativeTime, renderSmtp, setView, showDialog, stackEnvHtml, state, toast };
