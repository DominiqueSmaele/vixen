// The Webhooks view: the tunnel's switch, each app's webhook address, and the webhooks Vixen
// caught with how each app answered, to read, replay or delete. Settings > Webhooks, where the
// tunnel is chosen and its keys saved, is drawn here too and placed by settings.ts.
// Uses the helpers app.ts defines ($, need, closest, call, invoke, listen, toast, escapeHtml,
// relativeTime, copyText, setView, showDialog, state).

import { $, call, closest, copyText, escapeHtml, invoke, listen, need, pageCovered, redrawKeepingTyped, relativeTime, setView, showDialog, state, toast } from './app.ts';
import { ContextMenu } from './context-menu.ts';
import type { TargetView } from './rust/TargetView.ts';
import type { TunnelProvider } from './rust/TunnelProvider.ts';
import type { TunnelSettings } from './rust/TunnelSettings.ts';
import type { WebhookDetail } from './rust/WebhookDetail.ts';
import type { WebhookStatus } from './rust/WebhookStatus.ts';
import type { WebhookSummary } from './rust/WebhookSummary.ts';
import { settingsRedrawn } from './settings-search.ts';
import { keptRowHtml, openSettingsSection, sending } from './settings.ts';
import { listKeyFor } from './shortcuts-logic.ts';
import { currentShortcuts } from './shortcuts.ts';
import * as Logic from './webhooks-logic.ts';

type WebhookState = {
    status: WebhookStatus | null;
    webhooks: WebhookSummary[];
    /** Webhooks that arrived since the list was last drawn, to highlight. */
    newIds: Set<string>;
    selectedId: string | null;
    detail: WebhookDetail | null;
    tab: 'request' | 'response';
    search: string;
    /** Switching on or off, or installing a tunnel's program. */
    busy: string | null;
};

const hooks: WebhookState = { status: null, webhooks: [], newIds: new Set(), selectedId: null, detail: null, tab: 'request', search: '', busy: null };

const icons = {
    webhook:
        '<svg viewBox="0 0 24 24"><path d="M9 17a3 3 0 1 1-4.5-2.6L8 8.5"/><path d="M15 17h-6"/><path d="M12 4.5a3 3 0 1 1 3.4 4.8L19 15.5"/><circle cx="18" cy="17" r="3"/></svg>',
    replay: '<svg viewBox="0 0 24 24"><path d="M4 12a8 8 0 1 0 2.3-5.6L4 8.6"/><path d="M4 4v4.6h4.6"/></svg>',
    trash: '<svg viewBox="0 0 24 24"><path d="M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/></svg>',
    link: '<svg viewBox="0 0 24 24"><path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1"/><path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/></svg>',
};

function providerName(id: TunnelProvider | undefined): string {
    return hooks.status?.providers.find((provider) => provider.id === id)?.name ?? 'the tunnel';
}

// ---- The tunnel -------------------------------------------------------------

function renderTunnel(): void {
    const status = hooks.status;
    const { on, disabled } = Logic.tunnelSwitch(status?.state, hooks.busy);
    const toggle = need('#webhooks-switch');
    toggle.classList.toggle('on', on);
    toggle.setAttribute('aria-checked', String(on));
    toggle.toggleAttribute('disabled', disabled);
    toggle.title = on ? 'Switch the tunnel off' : 'Switch the tunnel on';

    const { label, tone } = Logic.tunnelLabel(status?.state ?? 'off', providerName(status?.provider));
    const address =
        status?.state === 'on' && status.url
            ? `<span class="mono webhooks-address" title="${escapeHtml(status.url)}">${escapeHtml(status.url.replace('https://', ''))}</span>`
            : '';
    const problem = status?.state === 'failed' && status.error ? `<div class="webhooks-problem">${escapeHtml(status.error)}</div>` : '';
    need('#webhooks-tunnel').innerHTML = `
        <span class="status-text ${tone}"><span class="dot"></span>${escapeHtml(status?.state === 'off' ? `Off · ${providerName(status.settings.provider)}` : label)}</span>
        ${address}
        <button type="button" class="link-button" data-webhook-settings>Settings</button>
        ${problem}`;
    need('#nav-webhooks-on').hidden = status?.state !== 'on';
}

async function switchTunnel(on: boolean): Promise<void> {
    hooks.busy = on ? 'switch-on' : 'switch-off';
    if (hooks.status && on) hooks.status = { ...hooks.status, state: 'starting', error: null };
    renderTunnel();
    try {
        hooks.status = await call<WebhookStatus>('switch_webhooks', { on });
        if (on && hooks.status.url) toast(`Webhooks reach your apps through ${providerName(hooks.status.provider)}`);
    } catch {
        hooks.status = await invoke<WebhookStatus>('webhook_status');
    } finally {
        // A switch-off during a start finishes both; whichever ends last clears the flag.
        if (hooks.busy === (on ? 'switch-on' : 'switch-off')) hooks.busy = null;
        renderAll();
    }
}

// ---- The list ---------------------------------------------------------------

function visibleWebhooks(): WebhookSummary[] {
    return Logic.filterWebhooks(hooks.webhooks, hooks.search);
}

function renderList(): void {
    const list = need('#webhook-list');
    const shown = visibleWebhooks();
    if (hooks.webhooks.length === 0) {
        list.innerHTML = '<div class="list-empty">No webhooks yet</div>';
    } else if (shown.length === 0) {
        list.innerHTML = '<div class="list-empty">No webhooks match your search</div>';
    } else {
        list.innerHTML = shown
            .map((webhook) => {
                const classes = ['mail-item', 'webhook-item', webhook.id === hooks.selectedId ? 'selected' : '', hooks.newIds.has(webhook.id) ? 'new' : ''].join(' ');
                return `
                    <button type="button" class="${classes}" data-webhook-id="${escapeHtml(webhook.id)}">
                        <div class="mail-item-top">
                            <span class="webhook-item-path"><span class="webhook-method">${escapeHtml(webhook.method)}</span>${escapeHtml(webhook.path)}</span>
                            <span class="mail-item-meta">${escapeHtml(relativeTime(webhook.received_at))}</span>
                        </div>
                        <div class="webhook-item-bottom">
                            <span class="webhook-answer ${Logic.answerTone(webhook)}">${escapeHtml(Logic.answerLabel(webhook))}</span>
                            <span class="mail-item-to">${webhook.replay_of ? 'Replay · ' : ''}${escapeHtml(webhook.target_label)}</span>
                        </div>
                    </button>`;
            })
            .join('');
    }
    hooks.newIds.clear();
    const count = hooks.webhooks.length;
    need('#webhooks-subtitle').textContent = count === 0 ? '' : `${count} ${count === 1 ? 'webhook' : 'webhooks'}`;
}

async function selectWebhook(id: string | null): Promise<void> {
    hooks.selectedId = id;
    hooks.detail = null;
    renderList();
    if (id) {
        const detail = await call<WebhookDetail>('get_webhook', { id });
        if (hooks.selectedId !== id) return;
        hooks.detail = detail;
    }
    renderDetail();
}

function moveSelection(step: number): void {
    const shown = visibleWebhooks();
    if (!shown.length) return;
    const index = shown.findIndex((webhook) => webhook.id === hooks.selectedId);
    const next = shown[Math.min(Math.max(index + step, 0), shown.length - 1)];
    if (next && next.id !== hooks.selectedId) {
        void selectWebhook(next.id);
        requestAnimationFrame(() => document.querySelector(`[data-webhook-id="${CSS.escape(next.id)}"]`)?.scrollIntoView({ block: 'nearest' }));
    }
}

async function replay(id: string): Promise<void> {
    const open = hooks.selectedId;
    const replayed = await call<WebhookSummary>('replay_webhook', { id });
    toast(
        replayed.status == null ? `Not delivered: ${replayed.error ?? 'the app didn’t answer.'}` : `The app answered ${replayed.status}`,
        replayed.status != null && replayed.status < 400 ? 'success' : 'error',
    );
    // Another webhook opened while the app answered stays open.
    if (hooks.selectedId === open) await selectWebhook(replayed.id);
}

async function deleteWebhook(id: string): Promise<void> {
    const shown = visibleWebhooks();
    const index = shown.findIndex((webhook) => webhook.id === id);
    const next = id === hooks.selectedId ? (shown[index + 1] ?? shown[index - 1]) : undefined;
    await call('delete_webhook', { id });
    hooks.webhooks = hooks.webhooks.filter((webhook) => webhook.id !== id);
    if (id === hooks.selectedId) await selectWebhook(next?.id ?? null);
    else renderList();
}

async function clearWebhooks(): Promise<void> {
    if (!hooks.webhooks.length) return;
    const count = hooks.webhooks.length;
    const result = await showDialog({
        title: 'Delete all webhooks?',
        body: `All ${count} caught ${count === 1 ? 'webhook is' : 'webhooks are'} removed, with the answers your apps gave. This can't be undone.`,
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Delete all', value: 'delete', className: 'button-danger' },
        ],
    });
    if (!result) return;
    await call('clear_webhooks', { project: null });
    hooks.webhooks = [];
    await selectWebhook(null);
}

// ---- The detail: one webhook, or the apps' addresses --------------------------------

function tableHtml(rows: [string, string][]): string {
    return `<table class="headers-table">${rows.map(([name, value]) => `<tr><td>${escapeHtml(name)}</td><td>${escapeHtml(value)}</td></tr>`).join('')}</table>`;
}

function bodyHtml(body: string, contentType: string): string {
    const read = Logic.readBody(body, contentType);
    if (read.kind === 'empty') return '<div class="webhook-section-empty">No body</div>';
    if (read.kind === 'form') return tableHtml(read.fields);
    return `<pre class="code-view">${escapeHtml(read.text)}</pre>`;
}

function contentTypeOf(headers: [string, string][]): string {
    return headers.find(([name]) => name === 'content-type')?.[1] ?? '';
}

function renderDetail(): void {
    const container = need('#webhook-detail');
    const detail = hooks.detail;
    if (!detail) {
        container.innerHTML = addressesHtml();
        return;
    }
    const webhook = detail.summary;
    const answer = webhook.status == null ? escapeHtml(webhook.error ?? 'The app didn’t answer.') : `Answered in ${webhook.duration_ms} ms`;
    const tab = (id: WebhookState['tab'], label: string) => `<button type="button" data-webhook-tab="${id}" class="${hooks.tab === id ? 'active' : ''}">${label}</button>`;
    const body =
        hooks.tab === 'request'
            ? `<h3 class="webhook-section-title">Body</h3>${bodyHtml(detail.body, webhook.content_type)}<h3 class="webhook-section-title">Headers</h3>${tableHtml(detail.headers)}`
            : webhook.status == null
              ? `<div class="webhook-section-empty">${escapeHtml(webhook.error ?? 'The app didn’t answer.')}</div>`
              : `<h3 class="webhook-section-title">Body</h3>${bodyHtml(detail.response_body, contentTypeOf(detail.response_headers))}<h3 class="webhook-section-title">Headers</h3>${tableHtml(detail.response_headers)}`;
    container.innerHTML = `
        <div class="detail-header" data-tauri-drag-region>
            <div class="detail-actions">
                <button type="button" class="icon-button" data-webhook-replay="${escapeHtml(webhook.id)}" title="Send to the app again">${icons.replay}</button>
                <button type="button" class="icon-button danger" data-webhook-delete="${escapeHtml(webhook.id)}" title="Delete (⌫)">${icons.trash}</button>
            </div>
            <h2 class="detail-subject webhook-title"><span class="webhook-method">${escapeHtml(webhook.method)}</span>${escapeHtml(webhook.path)}</h2>
            <div class="webhook-facts">
                <span class="webhook-answer ${Logic.answerTone(webhook)}">${escapeHtml(Logic.answerLabel(webhook))}</span>
                <span>${answer}</span>
                <span>·</span>
                <span>${escapeHtml(webhook.target_label)}${webhook.project && webhook.project !== webhook.target_label ? ` (${escapeHtml(webhook.project)})` : ''}</span>
                <span>·</span>
                <span title="${escapeHtml(webhook.received_at)}">${escapeHtml(relativeTime(webhook.received_at))}</span>
                ${webhook.replay_of ? '<span>·</span><span>A replay</span>' : ''}
            </div>
        </div>
        <div class="detail-tabs">
            <div class="segmented">${tab('request', 'Request')}${tab('response', 'Response')}</div>
        </div>
        <div class="detail-body webhook-body">${body}</div>`;
}

function targetHtml(target: TargetView): string {
    const url = target.url;
    const copy = url ? `<button type="button" class="button button-ghost" data-copy="${escapeHtml(url)}">Copy</button>` : '';
    const where = target.problem
        ? `<div class="webhook-target-problem">${escapeHtml(target.problem)}</div>`
        : `<div class="webhook-target-app">Sent on to <span class="mono">${escapeHtml(target.app_url ?? '')}</span></div>`;
    return `
        <div class="webhook-target" data-webhook-target="${escapeHtml(target.id)}">
            <div class="webhook-target-head">
                <span class="webhook-target-name">${escapeHtml(target.label)}</span>
                <span class="webhook-target-kind">${target.is_agent ? `Agent · ${escapeHtml(target.project)}` : 'Your checkout'}</span>
            </div>
            <div class="webhook-target-url">
                <span class="mono" title="${escapeHtml(url ?? '')}">${url ? escapeHtml(url) : 'Switch the tunnel on to get an address.'}</span>${copy}
            </div>
            ${where}
        </div>`;
}

function addressesHtml(): string {
    const status = hooks.status;
    const targets = status?.targets ?? [];
    const on = status?.state === 'on';
    const example = on ? targets.find((target) => target.url)?.url : null;
    const intro = on
        ? `Each app has its own address. Put its address and your app’s own path in the provider’s webhook URL, such as <span class="mono">${escapeHtml(Logic.exampleUrl(example ?? '…'))}</span> for Mollie.`
        : 'Switch the tunnel on to give each app a public address. Services such as Mollie and Stripe send their webhooks there, and Vixen keeps them here and passes them on to the app.';
    return `
        <div class="webhook-addresses" data-tauri-drag-region>
            <div class="empty-icon">${icons.webhook}</div>
            <div class="empty-title">${on ? 'Your apps’ webhook addresses' : 'Catch webhooks'}</div>
            <p class="webhook-intro">${intro}</p>
            ${on ? '' : `<button type="button" class="button button-primary" data-webhook-switch-on ${hooks.busy ? 'disabled' : ''}>Switch On</button>`}
            <div class="webhook-targets">${targets.length ? targets.map(targetHtml).join('') : '<div class="list-empty">Add a project to give its app an address.</div>'}</div>
            <p class="webhook-note">
                Agents’ worktrees get the address in <span class="mono">.env</span> as <span class="mono">VIXEN_WEBHOOK_URL</span>. Add that key to your own checkout’s
                <span class="mono">.env</span> and Vixen keeps it up to date there too. Agents’ worktrees have it empty while the tunnel is off.
            </p>
        </div>`;
}

function renderAll(): void {
    renderTunnel();
    renderList();
    renderDetail();
    renderSettingsWebhooks(true);
}

/** Give an app a new address, after asking: the old one stops working at once. */
async function renewAddress(target: string): Promise<void> {
    const label = hooks.status?.targets.find((candidate) => candidate.id === target)?.label ?? 'this app';
    const result = await showDialog({
        title: `Give “${label}” a new address?`,
        body: 'The old address stops working. Update it wherever you pasted it.',
        actions: [
            { label: 'Cancel', value: null },
            { label: 'New Address', value: 'renew', className: 'button-danger' },
        ],
    });
    if (!result) return;
    hooks.status = await call<WebhookStatus>('renew_webhook_address', { target });
    renderAll();
    toast('The app has a new address');
}

// ---- Settings > Webhooks ----------------------------------------------------

/** The hub's webhook API, as Settings last gave it; empty until the hub listens. */
let webhookApi = '';

/** The section, for settings.ts to place; `mailApi` is the hub's mail API, beside which the webhook API lives. */
function webhooksSectionHtml(mailApi?: string): string {
    if (mailApi !== undefined) webhookApi = mailApi.replace(/\/api\/mails$/, '/api/webhooks');
    const status = hooks.status;
    if (!status) return '<section class="settings-section" id="settings-webhooks"><p class="settings-intro">Loading…</p></section>';
    const settings = status.settings;
    const chosen = settings.provider;
    const choices = status.providers
        .map(
            (provider) => `
            <button type="button" role="radio" aria-checked="${provider.id === chosen}" class="${provider.id === chosen ? 'active' : ''}" data-tunnel-provider="${provider.id}">${escapeHtml(provider.name)}</button>`,
        )
        .join('');
    const provider = status.providers.find((candidate) => candidate.id === chosen);
    const program = provider?.path
        ? `<span class="mono settings-path" title="${escapeHtml(provider.path)}">${escapeHtml(provider.path)}</span>`
        : `<span class="settings-help">${escapeHtml(provider?.install_help ?? '')}</span>${
              provider?.installable
                  ? `<button type="button" class="button" data-install-tunnel="${chosen}" ${hooks.busy === 'install' ? 'disabled' : ''}>${hooks.busy === 'install' ? 'Installing…' : 'Install'}</button>`
                  : ''
          }`;
    const field = (name: keyof TunnelSettings, label: string, placeholder: string) =>
        `<label>${label}<input class="input" name="${name}" value="${escapeHtml(String(settings[name] ?? ''))}" placeholder="${escapeHtml(placeholder)}" spellcheck="false" autocomplete="off"></label>`;
    const key = (name: string, label: string, saved: boolean, placeholder: string) =>
        `<label>${label}<input class="input" type="password" name="${name}" placeholder="${saved ? 'Saved in the Keychain' : escapeHtml(placeholder)}" autocomplete="off" spellcheck="false"></label>`;
    let fields = '';
    if (chosen === 'ngrok') {
        fields =
            key('ngrok_key', 'Authtoken', provider?.has_key ?? false, 'The one ngrok saved, if any') +
            field('ngrok_domain', 'Static domain', 'A new address each time') +
            '<p class="settings-help tunnel-form-help">Free ngrok accounts get one static domain: with it, addresses stay the same across restarts.</p>';
    } else if (chosen === 'expose') {
        fields =
            field('expose_subdomain', 'Subdomain', 'A new one each time') +
            field('expose_domain', 'Domain', 'Expose’s own') +
            '<p class="settings-help tunnel-form-help">Run <span class="mono">expose token</span> with your token once in a terminal. Subdomains and domains need Expose Pro.</p>';
    } else {
        fields =
            '<p class="settings-help tunnel-form-help">Cloudflare’s quick tunnels are free and need no account. The address changes each time the tunnel starts; Vixen updates your apps’ <span class="mono">.env</span>.</p>';
    }
    const saveButtons =
        chosen === 'cloudflared'
            ? ''
            : `<div class="relay-actions">${provider?.has_key ? `<button type="button" class="button button-ghost" data-remove-tunnel-key="${chosen}">Remove Key</button>` : ''}<button class="button" type="submit">Save</button></div>`;
    const running = status.state === 'on' || status.state === 'starting';
    return `
        <section class="settings-section" id="settings-webhooks">
            <h2>Webhooks</h2>
            <p class="settings-intro">A tunnel gives Vixen a public address, so services such as Mollie and Stripe can send webhooks to apps on this Mac. Switch it on in the Webhooks view.</p>
            <div class="settings-card">
                <div class="settings-row" data-words="public address provider domain subdomain authtoken token">
                    <div class="settings-text">
                        <div class="settings-label">Tunnel</div>
                        <div class="settings-help">${running ? 'Changes apply the next time you switch it on.' : 'Which service carries webhooks to Vixen.'}</div>
                    </div>
                    <div class="settings-control"><div class="segmented" role="radiogroup">${choices}</div></div>
                </div>
                <div class="settings-row" data-words="tunnel path install">
                    <div class="settings-text"><div class="settings-label">Program</div></div>
                    <div class="settings-control">${program}</div>
                </div>
                <div class="settings-row settings-row-stack" data-row="tunnel-form" data-label="${escapeHtml(provider?.name ?? 'Tunnel')} settings">
                    <form class="relay-form tunnel-form" id="tunnel-form">${fields}${saveButtons}</form>
                </div>
                ${keptRowHtml('webhooks')}
                <div class="settings-row" data-words="latest wait automated">
                    <div class="settings-text">
                        <div class="settings-label">Test API</div>
                        <div class="settings-help">Your tests read caught webhooks here: add <span class="mono">/latest?path=…</span> or <span class="mono">/wait?path=…</span>.</div>
                    </div>
                    <div class="settings-control">${
                        webhookApi
                            ? `<span class="mono settings-path" title="${escapeHtml(webhookApi)}">${escapeHtml(webhookApi)}</span><button class="button button-ghost" type="button" data-copy="${escapeHtml(webhookApi)}">Copy</button>`
                            : '<span class="settings-help">Starting…</span>'
                    }</div>
                </div>
            </div>
        </section>`;
}

/** Draw the Webhooks section of Settings again; with `keepTyped`, without losing what is being typed in its form. */
function renderSettingsWebhooks(keepTyped = false): void {
    const section = $('#settings-webhooks');
    if (section && keepTyped) redrawKeepingTyped(section, webhooksSectionHtml());
    else if (section) section.outerHTML = webhooksSectionHtml();
    settingsRedrawn();
}

function settingsFromForm(form: HTMLFormElement | null, provider: TunnelProvider): TunnelSettings {
    const current = hooks.status?.settings ?? { provider, ngrok_domain: '', expose_subdomain: '', expose_domain: '' };
    const value = (name: string): string | null => {
        const input = form?.elements.namedItem(name);
        return input instanceof HTMLInputElement ? input.value.trim() : null;
    };
    return {
        provider,
        ngrok_domain: value('ngrok_domain') ?? current.ngrok_domain,
        expose_subdomain: value('expose_subdomain') ?? current.expose_subdomain,
        expose_domain: value('expose_domain') ?? current.expose_domain,
    };
}

async function saveTunnelSettings(settings: TunnelSettings, ngrokKey: string | null = null): Promise<void> {
    hooks.status = await call<WebhookStatus>('save_webhook_settings', { settings, ngrokKey });
    renderAll();
}

async function submitTunnelForm(form: HTMLFormElement): Promise<void> {
    const provider = hooks.status?.settings.provider ?? 'cloudflared';
    const input = form.elements.namedItem('ngrok_key');
    const key = input instanceof HTMLInputElement ? input.value.trim() : '';
    await saveTunnelSettings(settingsFromForm(form, provider), key || null);
    // Saved, so nothing typed is left to keep: the key leaves its field.
    renderSettingsWebhooks();
    toast('Saved');
}

async function installTunnel(provider: TunnelProvider): Promise<void> {
    hooks.busy = 'install';
    renderSettingsWebhooks(true);
    try {
        hooks.status = await call<WebhookStatus>('install_tunnel', { provider });
        toast(`${providerName(provider)} is installed`);
    } catch {
        // call() showed why.
    } finally {
        hooks.busy = null;
        renderAll();
    }
}

// ---- Events -----------------------------------------------------------------

function bindEvents(): void {
    need('#webhooks-switch').addEventListener('click', () => void switchTunnel(!Logic.tunnelSwitch(hooks.status?.state, hooks.busy).on));
    need('#webhooks-clear').addEventListener('click', () => void clearWebhooks());
    need('#webhooks-addresses').addEventListener('click', () => void selectWebhook(null));

    const search = need<HTMLInputElement>('#webhook-search');
    search.addEventListener('input', () => {
        hooks.search = search.value;
        renderList();
    });

    document.addEventListener('click', (event) => {
        const item = closest(event, '[data-webhook-id]');
        if (item?.dataset.webhookId) return void selectWebhook(item.dataset.webhookId);
        const button = closest(event, 'button');
        const data = button?.dataset;
        if (!data) return;
        if (data.webhookReplay) return void replay(data.webhookReplay);
        if (data.webhookDelete) return void deleteWebhook(data.webhookDelete);
        if (data.webhookTab === 'request' || data.webhookTab === 'response') {
            hooks.tab = data.webhookTab;
            return renderDetail();
        }
        if (data.webhookSettings !== undefined) return openSettingsSection('webhooks');
        if (data.webhookSwitchOn !== undefined) return void switchTunnel(true);
        if (data.tunnelProvider) {
            const provider = data.tunnelProvider;
            if (provider === 'cloudflared' || provider === 'ngrok' || provider === 'expose')
                void saveTunnelSettings(settingsFromForm($<HTMLFormElement>('#tunnel-form'), provider));
            return;
        }
        if (data.installTunnel === 'cloudflared' || data.installTunnel === 'ngrok') return void installTunnel(data.installTunnel);
        if (data.removeTunnelKey === 'ngrok') return void saveTunnelSettings(settingsFromForm($<HTMLFormElement>('#tunnel-form'), 'ngrok'), '');
    });

    // Settings' own handler keeps the page from reloading; this one saves.
    document.addEventListener('submit', (event) => {
        const form = event.target;
        if (form instanceof HTMLFormElement && form.id === 'tunnel-form') {
            event.preventDefault();
            const saving = submitTunnelForm(form);
            sending(form, saving);
            saving.catch(() => {});
        }
    });

    document.addEventListener('keydown', (event) => {
        const typing = ['INPUT', 'TEXTAREA'].includes(document.activeElement?.tagName ?? '');
        if (typing || pageCovered() || state.view !== 'webhooks') return;
        if (event.key === 'Escape' && hooks.selectedId) void selectWebhook(null);
        const key = listKeyFor(event, currentShortcuts());
        if (key === 'next' || key === 'previous') {
            event.preventDefault();
            moveSelection(key === 'next' ? 1 : -1);
        }
        if (key === 'delete' && hooks.selectedId) void deleteWebhook(hooks.selectedId);
        if (key === 'search') {
            event.preventDefault();
            need('#webhook-search').focus();
        }
    });

    // Keep the relative times fresh.
    setInterval(renderList, 60_000);
}

/** How many webhooks Settings keeps. */
let webhooksKept = Number.POSITIVE_INFINITY;

/** Take how many webhooks Settings keeps, and drop the older ones the store deleted. */
function takeWebhooksKept(limit: number): void {
    webhooksKept = limit;
    if (hooks.webhooks.length <= limit) return;
    hooks.webhooks = hooks.webhooks.slice(0, limit);
    if (hooks.selectedId && !hooks.webhooks.some((webhook) => webhook.id === hooks.selectedId)) void selectWebhook(null);
    else renderList();
}

async function listenToBackend(): Promise<void> {
    await listen<WebhookSummary>('webhook-received', ({ payload }) => {
        hooks.webhooks = Logic.withArrival(hooks.webhooks, payload, webhooksKept);
        hooks.newIds.add(payload.id);
        renderList();
        if (state.view !== 'webhooks')
            toast(`Webhook: ${payload.method} ${payload.path} · ${Logic.answerLabel(payload)}`, payload.status != null && payload.status < 400 ? 'success' : 'error');
    });
    await listen<WebhookStatus>('webhooks-changed', ({ payload }) => {
        hooks.status = payload;
        renderTunnel();
        if (!hooks.detail) renderDetail();
        renderSettingsWebhooks(true);
    });
}

async function initWebhooks(): Promise<void> {
    bindEvents();
    await listenToBackend();
    const [status, webhooks] = await Promise.all([invoke<WebhookStatus>('webhook_status'), invoke<WebhookSummary[]>('list_webhooks')]);
    hooks.status = status;
    hooks.webhooks = webhooks;
    renderAll();
}

/** Open the Webhooks view, from the palette or the menu bar. */
function openWebhooks(): void {
    setView('webhooks');
}

// ---- Right-click menus ------------------------------------------------------

ContextMenu.register('[data-webhook-id]', (item) => {
    const webhook = hooks.webhooks.find((candidate) => candidate.id === item.dataset.webhookId);
    if (!webhook) return [];
    const target = hooks.status?.targets.find((candidate) => candidate.id === webhook.target);
    return [
        { label: 'Open', hidden: webhook.id === hooks.selectedId, run: () => selectWebhook(webhook.id) },
        { label: 'Send Again', run: () => replay(webhook.id) },
        ContextMenu.SEPARATOR,
        { label: 'Copy Path', run: () => copyText(webhook.path) },
        {
            label: 'Copy as curl',
            disabled: !target?.app_url,
            run: async () => copyText(Logic.curlCommand(await call<WebhookDetail>('get_webhook', { id: webhook.id }), target?.app_url ?? '')),
        },
        ContextMenu.SEPARATOR,
        { label: 'Delete', shortcut: webhook.id === hooks.selectedId ? '⌫' : '', danger: true, run: () => deleteWebhook(webhook.id) },
        { label: 'Delete All Webhooks…', danger: true, run: () => clearWebhooks() },
    ];
});

ContextMenu.register('.webhook-target', (item) => {
    const url = item.querySelector<HTMLElement>('[data-copy]')?.dataset.copy;
    const target = item.dataset.webhookTarget ?? '';
    return [
        { label: 'Copy Address', disabled: !url, run: () => copyText(url ?? '') },
        ContextMenu.SEPARATOR,
        { label: 'New Address', disabled: !target, run: () => renewAddress(target) },
    ];
});

export { initWebhooks, openWebhooks, takeWebhooksKept, webhooksSectionHtml };
