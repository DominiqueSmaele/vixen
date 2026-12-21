// What the Webhooks view shows, worked out without the DOM: how a body reads, how an answer
// fared, what the tunnel's switch says, and a webhook as a curl command.
import { prettyJson } from './json-logic.ts';
import type { TunnelState } from './rust/TunnelState.ts';
import type { WebhookDetail } from './rust/WebhookDetail.ts';
import type { WebhookSummary } from './rust/WebhookSummary.ts';

/** A body, as it reads best: JSON indented, a form as its fields, anything else as it came. */
type Body = { kind: 'json'; text: string } | { kind: 'form'; fields: [string, string][] } | { kind: 'text'; text: string } | { kind: 'empty' };

function readBody(body: string, contentType: string): Body {
    if (!body) return { kind: 'empty' };
    const type = contentType.toLowerCase();
    if (type.includes('json') || /^\s*[[{]/.test(body)) {
        const pretty = prettyJson(body);
        // Not JSON after all: shown as it came.
        if (pretty !== null) return { kind: 'json', text: pretty };
    }
    if (type.includes('x-www-form-urlencoded')) {
        return { kind: 'form', fields: [...new URLSearchParams(body).entries()] };
    }
    return { kind: 'text', text: body };
}

/** How the app's answer fared: green for 2xx, amber for redirects, red for errors and no answer. */
function answerTone(webhook: Pick<WebhookSummary, 'status'>): 'ok' | 'warning' | 'error' {
    const status = webhook.status;
    if (status == null || status >= 400) return 'error';
    return status >= 300 ? 'warning' : 'ok';
}

/** The answer in a word or number: `200`, or `No answer` when the app couldn't be reached. */
function answerLabel(webhook: Pick<WebhookSummary, 'status'>): string {
    return webhook.status == null ? 'No answer' : String(webhook.status);
}

/** What the tunnel's switch and status line say. */
function tunnelLabel(state: TunnelState, provider: string): { label: string; tone: 'ok' | 'warning' | 'error' | 'off' } {
    switch (state) {
        case 'on':
            return { label: `On through ${provider}`, tone: 'ok' };
        case 'starting':
            return { label: `Starting ${provider}…`, tone: 'warning' };
        case 'failed':
            return { label: `${provider} stopped`, tone: 'error' };
        default:
            return { label: 'Off', tone: 'off' };
    }
}

/**
 * The tunnel's switch: on while the tunnel is on or starting, so a click during a slow start
 * switches it off. Only a switch-off on its way disables it.
 */
function tunnelSwitch(state: TunnelState | undefined, busy: string | null): { on: boolean; disabled: boolean } {
    return { on: state === 'on' || state === 'starting', disabled: state === undefined || busy === 'switch-off' };
}

/** How many caught webhooks Vixen keeps: `MAX_KEPT` in src-tauri/src/webhooks/mod.rs. */
const MAX_KEPT = 1000;

/** The list with `webhook` arrived on top, no longer than the store keeps. */
function withArrival(webhooks: WebhookSummary[], webhook: WebhookSummary, limit = MAX_KEPT): WebhookSummary[] {
    return [webhook, ...webhooks.filter((kept) => kept.id !== webhook.id)].slice(0, limit);
}

/** The webhooks a search finds: in the path, the app's name, the method or the status. */
function filterWebhooks(webhooks: WebhookSummary[], query: string): WebhookSummary[] {
    const words = query.trim().toLowerCase();
    if (!words) return webhooks;
    return webhooks.filter((webhook) =>
        [webhook.path, webhook.target_label, webhook.project, webhook.method, answerLabel(webhook)].some((field) => field.toLowerCase().includes(words)),
    );
}

/** `text` in single quotes for a shell. */
function shellQuote(text: string): string {
    return `'${text.replaceAll("'", `'\\''`)}'`;
}

/** Headers a curl command leaves out: about the connection, or added by the tunnel. */
const notCopied = new Set([
    'host',
    'content-length',
    'connection',
    'accept-encoding',
    'x-forwarded-for',
    'x-forwarded-proto',
    'x-forwarded-host',
    'cdn-loop',
    'cf-ray',
    'cf-ipcountry',
    'cf-connecting-ip',
    'cf-visitor',
    'cf-warp-tag-id',
]);

/** The webhook as a curl command, sent to `base` (the app's address) to try it again by hand. */
function curlCommand(detail: WebhookDetail, base: string): string {
    const parts = ['curl', '-X', shellQuote(detail.summary.method), shellQuote(`${base.replace(/\/$/, '')}${detail.summary.path}`)];
    for (const [name, value] of detail.headers) {
        if (!notCopied.has(name)) parts.push('-H', shellQuote(`${name}: ${value}`));
    }
    // --data-raw, as --data-binary would read a body starting with @ from a local file.
    if (detail.body) parts.push('--data-raw', shellQuote(detail.body));
    return parts.join(' ');
}

/** The example the addresses panel gives: where Mollie's `webhookUrl` points. */
function exampleUrl(address: string): string {
    return `${address}/webhooks/mollie`;
}

export { readBody, answerTone, answerLabel, tunnelLabel, tunnelSwitch, withArrival, MAX_KEPT, filterWebhooks, shellQuote, curlCommand, exampleUrl };
export type { Body };
