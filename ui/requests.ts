// The Requests view: what the apps of tasks and projects did on each request, with its queries, log lines,
// dumps, jobs and HTTP calls, and what stands out in them. Vixen records it while runtime context
// is on, which can be switched on from here too. The list follows `requests-changed`.

import { agentState, selectAgent } from './agents.ts';
import { call, closest, copyText, escapeHtml, listen, need, pageCovered, relativeTime, showDialog, state } from './app.ts';
import { ContextMenu } from './context-menu.ts';
import { prettyJson } from './json-logic.ts';
import { projectOf } from './project-apps-logic.ts';
import * as Logic from './requests-logic.ts';
import type { Preferences } from './rust/Preferences.ts';
import type { RequestDetail } from './rust/RequestDetail.ts';
import type { RequestSummary } from './rust/RequestSummary.ts';
import { savePreference } from './settings.ts';
import { listKeyFor } from './shortcuts-logic.ts';
import { currentShortcuts } from './shortcuts.ts';

/** How long a busy app's requests are gathered before the list is read again. */
const GATHER_MS = 300;

type RequestsState = {
    /** Whether Vixen records requests; null until the settings are loaded. */
    on: boolean | null;
    requests: RequestSummary[];
    selectedId: string | null;
    detail: RequestDetail | null;
    /** The part picked last, kept from one request to the next. */
    part: Logic.Part;
    search: string;
    problemsOnly: boolean;
};

const view: RequestsState = { on: null, requests: [], selectedId: null, detail: null, part: 'queries', search: '', problemsOnly: false };

/** Reading the list, and whether something changed since that began. */
const reading = { now: false, again: false };
/** A press on the list: redrawing it under the pointer would lose the click. */
const press = { down: false, redraw: false };

const ICON = '<svg viewBox="0 0 24 24"><path d="M3 12h4l3-8 4 16 3-8h4"/></svg>';
const COPY = '<svg viewBox="0 0 24 24"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15H4V6a2 2 0 0 1 2-2h9v1"/></svg>';

/** The task or project whose app it was. */
function titleOf(agentId: string): string {
    const project = projectOf(agentId);
    if (project !== null) return agentState.projects.find((candidate) => candidate.id === project)?.name ?? '';
    return agentState.agents.find((agent) => agent.id === agentId)?.title ?? '';
}

function visibleRequests(): RequestSummary[] {
    return Logic.filterRequests(view.requests, view.search, view.problemsOnly, titleOf);
}

// ---- The list ---------------------------------------------------------------

/** Read what Vixen recorded, once more after GATHER_MS while more keeps coming in. */
async function refresh(): Promise<void> {
    if (reading.now) {
        reading.again = true;
        return;
    }
    reading.now = true;
    try {
        do {
            reading.again = false;
            view.requests = await call<RequestSummary[]>('list_requests');
            if (view.detail && !Logic.staysOpen(view.detail.summary, view.requests)) await select(null);
            else renderList();
            if (!view.detail) renderDetail();
            await new Promise((resolve) => setTimeout(resolve, GATHER_MS));
        } while (reading.again && state.view === 'requests');
    } catch {
        // call() said why; the next change tries again.
    } finally {
        reading.now = false;
    }
}

function itemHtml(request: RequestSummary): string {
    const flags = Logic.flags(request)
        .map((flag) => `<span class="webhook-answer warning">${escapeHtml(flag)}</span>`)
        .join('');
    const took = Logic.duration(request.duration_ms);
    return `
        <button type="button" class="mail-item webhook-item ${request.id === view.selectedId ? 'selected' : ''}" data-request-id="${escapeHtml(request.id)}">
            <div class="mail-item-top">
                <span class="webhook-item-path" title="${escapeHtml(request.url)}"><span class="webhook-method">${escapeHtml(Logic.methodLabel(request))}</span>${escapeHtml(request.url)}</span>
                <span class="mail-item-meta">${escapeHtml(took)}</span>
            </div>
            <div class="webhook-item-bottom">
                <span class="webhook-answer ${Logic.answerTone(request)}">${escapeHtml(Logic.answerLabel(request))}</span>
                ${flags}
                <span class="mail-item-to">${escapeHtml(titleOf(request.agent_id))}</span>
            </div>
        </button>`;
}

function renderList(): void {
    if (press.down) {
        press.redraw = true;
        return;
    }
    const shown = visibleRequests();
    const empty = view.requests.length === 0 ? 'No requests yet' : view.search.trim() ? 'No requests match your search' : 'No problems found';
    need('#request-list').innerHTML = shown.length ? shown.map(itemHtml).join('') : `<div class="list-empty">${empty}</div>`;
    need('#requests-subtitle').textContent = view.requests.length ? Logic.count(view.requests.length, 'request', 'requests') : '';
    document.querySelectorAll<HTMLElement>('[data-requests-show]').forEach((button) => {
        const active = (button.dataset.requestsShow === 'problems') === view.problemsOnly;
        button.classList.toggle('active', active);
        button.setAttribute('aria-pressed', String(active));
    });
}

async function select(id: string | null): Promise<void> {
    view.selectedId = id;
    if (!id) view.detail = null;
    renderList();
    if (id) {
        try {
            const detail = await call<RequestDetail>('get_request', { id });
            if (view.selectedId !== id) return;
            view.detail = detail;
        } catch {
            // Dropped since the list was read: call() said so.
            if (view.selectedId !== id) return;
            view.selectedId = null;
            view.detail = null;
            void refresh();
        }
    }
    renderDetail();
}

function moveSelection(step: number): void {
    const shown = visibleRequests();
    const index = shown.findIndex((request) => request.id === view.selectedId);
    const next = shown[Math.min(Math.max(index + step, 0), shown.length - 1)];
    if (!next || next.id === view.selectedId) return;
    void select(next.id);
    requestAnimationFrame(() => document.querySelector(`[data-request-id="${CSS.escape(next.id)}"]`)?.scrollIntoView({ block: 'nearest' }));
}

async function clearRequests(): Promise<void> {
    if (!view.requests.length) return;
    const clear = await showDialog({
        title: 'Delete all requests?',
        body: 'Agents can’t read them any more either.',
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Delete all', value: 'delete', className: 'button-danger' },
        ],
    });
    if (!clear) return;
    await call('clear_requests');
    view.requests = [];
    await select(null);
}

// ---- One request ------------------------------------------------------------

function cardHtml(content: string): string {
    return `<div class="webhook-part-card">${content}</div>`;
}

function badgeHtml(text: string, tone: Logic.Tone | null): string {
    return `<span class="webhook-answer ${tone ?? 'plain'}">${escapeHtml(text)}</span>`;
}

/** One entry of a part: what it is at its left, its text, and how long it took at its right. */
function rowHtml(badge: string, text: string, side: string, copy: string, more = ''): string {
    return `
        <div class="request-row" data-request-copy="${escapeHtml(copy)}">
            <span class="request-row-badge">${badge}</span>
            <div class="request-row-text"><pre>${escapeHtml(text)}</pre>${more}</div>
            <span class="request-row-side">${side}</span>
            <button type="button" class="icon-button" data-copy="${escapeHtml(copy)}" title="Copy">${COPY}</button>
        </div>`;
}

function queriesHtml(detail: RequestDetail): string {
    const repeated = detail.repeated
        .map((group) => rowHtml(badgeHtml(`${group.queries.length}×`, 'warning'), group.sql, escapeHtml(Logic.duration(group.duration_ms)), group.sql))
        .join('');
    const marks = Logic.queryMarks(detail);
    const queries = detail.queries
        .map((query, place) => {
            const mark = marks.get(place);
            const badges = (mark?.times ? badgeHtml(`${mark.times}×`, 'warning') : '') + (mark?.slow ? badgeHtml('Slow', 'warning') : '');
            return rowHtml(`<span class="request-number">${place + 1}</span>`, query.sql, `${badges}${escapeHtml(Logic.duration(query.duration_ms))}`, query.sql);
        })
        .join('');
    const took = Logic.queriesTook(detail);
    const title = `All queries${took == null ? '' : ` · ${Logic.duration(took)}`}`;
    return (
        (repeated ? `<section class="webhook-part" id="request-repeated"><header><h3>Repeated, often one per row</h3></header>${cardHtml(repeated)}</section>` : '') +
        `<section class="webhook-part" id="request-queries"><header><h3>${escapeHtml(title)}</h3></header>${cardHtml(queries)}</section>`
    );
}

function partHtml(detail: RequestDetail, part: Logic.Part): string {
    switch (part) {
        case 'queries':
            return queriesHtml(detail);
        case 'logs':
            return cardHtml(
                detail.logs
                    .map((line) => {
                        const context = line.context && (prettyJson(line.context) ?? line.context);
                        const more = context ? `<pre class="request-more">${escapeHtml(context)}</pre>` : '';
                        return rowHtml(badgeHtml(line.level || 'log', Logic.levelTone(line.level)), line.message, '', context ? `${line.message}\n${context}` : line.message, more);
                    })
                    .join(''),
            );
        case 'dumps':
            return cardHtml(
                detail.dumps.map((dump) => rowHtml('', dump.text, '', dump.text, dump.source ? `<div class="request-more">${escapeHtml(dump.source)}</div>` : '')).join(''),
            );
        case 'jobs':
            return cardHtml(
                detail.jobs
                    .map((job) => {
                        const place = [job.connection, job.queue].filter(Boolean).join(' / ');
                        const more =
                            (place ? `<div class="request-more">${escapeHtml(place)}</div>` : '') + (job.error ? `<pre class="request-error">${escapeHtml(job.error)}</pre>` : '');
                        return rowHtml(
                            badgeHtml(job.status || 'queued', job.status === 'failed' ? 'error' : null),
                            job.name,
                            '',
                            job.error ? `${job.name}\n${job.error}` : job.name,
                            more,
                        );
                    })
                    .join(''),
            );
        case 'http':
            return cardHtml(
                detail.http
                    .map((sent) => {
                        const failed = sent.error !== '' || (sent.status ?? 0) >= 400;
                        const badge = badgeHtml(sent.status == null ? (sent.error ? 'Failed' : 'Sent') : String(sent.status), failed ? 'error' : 'ok');
                        const more = sent.error ? `<pre class="request-error">${escapeHtml(sent.error)}</pre>` : '';
                        return rowHtml(badge, `${sent.method} ${sent.url}`, escapeHtml(Logic.duration(sent.duration_ms)), sent.url, more);
                    })
                    .join(''),
            );
    }
}

/** With no request open: how to get some, or to pick one. */
function introHtml(): string {
    if (view.on === null) return '';
    const [title, help] = !view.on
        ? ['See what your apps do', 'Each request’s queries, logs, dumps, jobs and HTTP calls.']
        : view.requests.length
          ? ['Pick a request', 'See its queries, logs, dumps, jobs and HTTP calls.']
          : ['No requests yet', 'Open an app Vixen runs. Restart ones already running.'];
    const button = view.on ? '' : '<button type="button" class="button button-primary" data-requests-on>Switch On</button>';
    return `
        <div class="webhook-addresses">
            <div class="webhook-intro off">
                <div class="empty-icon">${ICON}</div>
                <div class="empty-title">${title}</div>
                <p>${help}</p>
                ${button}
            </div>
        </div>`;
}

function renderDetail(): void {
    const container = need('#request-detail');
    const detail = view.detail;
    if (!detail) {
        container.innerHTML = introHtml();
        return;
    }
    const request = detail.summary;
    const shown = Logic.partToShow(detail, view.part);
    const tabs = Logic.partsOf(detail)
        .map(
            ({ part, label, count }) =>
                `<button type="button" data-request-part="${part}" class="${part === shown ? 'active' : ''}">${label} <span class="request-count">${count}</span></button>`,
        )
        .join('');
    const title = titleOf(request.agent_id);
    const took = Logic.duration(request.duration_ms);
    const facts = [
        `<span class="webhook-answer ${Logic.answerTone(request)}">${escapeHtml(Logic.answerLabel(request))}</span>`,
        took && `<span>in ${escapeHtml(took)}</span>`,
        detail.route && `<span class="mono">${escapeHtml(detail.route)}</span>`,
        `<span title="${escapeHtml(request.received_at)}">${escapeHtml(relativeTime(request.received_at))}</span>`,
    ].filter(Boolean);
    container.innerHTML = `
        <div class="detail-header" data-tauri-drag-region>
            ${title && projectOf(request.agent_id) === null ? `<div class="detail-actions"><button type="button" class="button" data-request-task="${escapeHtml(request.agent_id)}" title="${escapeHtml(title)}">Open Task</button></div>` : ''}
            <h2 class="detail-subject webhook-title"><span class="webhook-method">${escapeHtml(Logic.methodLabel(request))}</span>${escapeHtml(request.url)}</h2>
            <div class="webhook-facts">${facts.join('')}</div>
        </div>
        <div class="detail-tabs">${tabs ? `<div class="segmented">${tabs}</div>` : ''}</div>
        <div class="detail-body webhook-body">
            ${shown ? partHtml(detail, shown) : '<div class="list-empty">No queries, log lines, dumps, jobs or HTTP calls</div>'}
            ${detail.left_out ? `<p class="webhook-note">${escapeHtml(Logic.count(detail.left_out, 'more entry was', 'more entries were'))} left out to save memory.</p>` : ''}
        </div>`;
}

// ---- Events -----------------------------------------------------------------

function bindEvents(): void {
    need('#requests-clear').addEventListener('click', () => void clearRequests());
    const search = need<HTMLInputElement>('#request-search');
    search.addEventListener('input', () => {
        view.search = search.value;
        renderList();
    });

    need('#request-list').addEventListener('pointerdown', () => (press.down = true));
    for (const end of ['pointerup', 'pointercancel', 'blur']) {
        window.addEventListener(end, () => {
            if (!press.down) return;
            press.down = false;
            // After the click this press makes, which still needs the item it began on.
            if (press.redraw) setTimeout(renderList);
            press.redraw = false;
        });
    }

    document.addEventListener('click', (event) => {
        const item = closest(event, '[data-request-id]');
        if (item?.dataset.requestId) return void select(item.dataset.requestId);
        const data = closest(event, 'button')?.dataset;
        if (!data) return;
        if (data.requestsShow) {
            view.problemsOnly = data.requestsShow === 'problems';
            return renderList();
        }
        if (data.requestPart) {
            view.part = data.requestPart as Logic.Part;
            return renderDetail();
        }
        if (data.requestTask) return void selectAgent(data.requestTask);
        if (data.requestsOn !== undefined) return void savePreference('runtime_context', true);
    });

    document.addEventListener('keydown', (event) => {
        const typing = ['INPUT', 'TEXTAREA'].includes(document.activeElement?.tagName ?? '');
        if (typing || pageCovered() || state.view !== 'requests') return;
        if (event.key === 'Escape' && view.selectedId) void select(null);
        const key = listKeyFor(event, currentShortcuts());
        if (key === 'next' || key === 'previous') {
            event.preventDefault();
            moveSelection(key === 'next' ? 1 : -1);
        }
        if (key === 'search') {
            event.preventDefault();
            need('#request-search').focus();
        }
    });

    window.addEventListener('vixen:view-changed', () => {
        if (state.view === 'requests') void refresh();
    });
    window.addEventListener('vixen:providers-changed', (event) => {
        const { preferences } = (event as CustomEvent<{ preferences: Preferences }>).detail;
        view.on = preferences.runtime_context ?? false;
        if (!view.detail) renderDetail();
    });
}

async function initRequests(): Promise<void> {
    bindEvents();
    renderList();
    await listen('requests-changed', () => {
        // Hidden, it reads the list when it's opened.
        if (state.view === 'requests') void refresh();
    });
}

ContextMenu.register('[data-request-id]', (item) => {
    const request = view.requests.find((candidate) => candidate.id === item.dataset.requestId);
    if (!request) return [];
    return [
        { label: 'Open', hidden: request.id === view.selectedId, run: () => select(request.id) },
        { label: 'Open Task', hidden: !titleOf(request.agent_id) || projectOf(request.agent_id) !== null, run: () => selectAgent(request.agent_id) },
        ContextMenu.SEPARATOR,
        { label: request.kind === 'job' ? 'Copy Name' : 'Copy Path', run: () => copyText(request.url) },
        ContextMenu.SEPARATOR,
        { label: 'Delete All Requests…', danger: true, run: () => clearRequests() },
    ];
});

ContextMenu.register('[data-request-copy]', (row) => [{ label: 'Copy', run: () => copyText(row.dataset.requestCopy ?? '') }]);

export { initRequests };
