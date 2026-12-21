import { expect, test } from 'vitest';
import * as Logic from '../webhooks-logic.ts';
import type { WebhookDetail } from '../rust/WebhookDetail.ts';
import type { WebhookSummary } from '../rust/WebhookSummary.ts';

function summary(overrides: Partial<WebhookSummary> = {}): WebhookSummary {
    return {
        id: '1-0',
        received_at: '2026-12-18T10:00:00+01:00',
        target: 'agent:a1',
        target_label: 'Fix checkout',
        project: 'Shop',
        method: 'POST',
        path: '/webhooks/mollie',
        content_type: 'application/x-www-form-urlencoded',
        size: 16,
        status: 200,
        error: null,
        duration_ms: 12,
        replay_of: null,
        ...overrides,
    };
}

test('shows a Mollie form post as its fields', () => {
    expect(Logic.readBody('id=tr_WDqYK6vllg&note=a+b%21', 'application/x-www-form-urlencoded')).toEqual({
        kind: 'form',
        fields: [
            ['id', 'tr_WDqYK6vllg'],
            ['note', 'a b!'],
        ],
    });
});

test('indents JSON, even when the content type leaves it out', () => {
    expect(Logic.readBody('{"type":"payment_intent.succeeded","data":{"id":1}}', 'application/json; charset=utf-8')).toEqual({
        kind: 'json',
        text: '{\n  "type": "payment_intent.succeeded",\n  "data": {\n    "id": 1\n  }\n}',
    });
    expect(Logic.readBody('[1,2]', '')).toEqual({ kind: 'json', text: '[\n  1,\n  2\n]' });
});

test('shows anything else as it came', () => {
    expect(Logic.readBody('{not json', 'application/json')).toEqual({ kind: 'text', text: '{not json' });
    expect(Logic.readBody('<xml/>', 'text/xml')).toEqual({ kind: 'text', text: '<xml/>' });
    expect(Logic.readBody('', 'application/json')).toEqual({ kind: 'empty' });
});

test('colours the app’s answer by how it fared', () => {
    expect(Logic.answerTone({ status: 204 })).toBe('ok');
    expect(Logic.answerTone({ status: 302 })).toBe('warning');
    expect(Logic.answerTone({ status: 500 })).toBe('error');
    expect(Logic.answerTone({ status: null })).toBe('error');
    expect(Logic.answerLabel({ status: null })).toBe('No answer');
    expect(Logic.answerLabel({ status: 419 })).toBe('419');
});

test('says what the tunnel is doing', () => {
    expect(Logic.tunnelLabel('on', 'ngrok')).toEqual({ label: 'On through ngrok', tone: 'ok' });
    expect(Logic.tunnelLabel('starting', 'Expose').tone).toBe('warning');
    expect(Logic.tunnelLabel('failed', 'Cloudflare Tunnel')).toEqual({ label: 'Cloudflare Tunnel stopped', tone: 'error' });
    expect(Logic.tunnelLabel('off', 'ngrok')).toEqual({ label: 'Off', tone: 'off' });
});

test('finds webhooks by path, app, method or status', () => {
    const list = [summary(), summary({ id: '2-0', path: '/stripe', target_label: 'Shop', status: 500 })];
    expect(Logic.filterWebhooks(list, 'mollie').map((webhook) => webhook.id)).toEqual(['1-0']);
    expect(Logic.filterWebhooks(list, '500').map((webhook) => webhook.id)).toEqual(['2-0']);
    expect(Logic.filterWebhooks(list, 'fix checkout').map((webhook) => webhook.id)).toEqual(['1-0']);
    expect(Logic.filterWebhooks(list, '  ')).toHaveLength(2);
});

test('sends the same request to the app, without the tunnel’s own headers, quoted for the shell', () => {
    const detail: WebhookDetail = {
        summary: summary({ path: "/webhooks/mollie?shop=ann's" }),
        headers: [
            ['host', 'dense-quiet-river-fox.trycloudflare.com'],
            ['content-type', 'application/x-www-form-urlencoded'],
            ['cf-ray', '8f1'],
            ['user-agent', 'Mollie HTTP client'],
        ],
        body: 'id=tr_1',
        response_headers: [],
        response_body: '',
    };
    expect(Logic.curlCommand(detail, 'http://127.0.0.1:8101/')).toBe(
        "curl -X 'POST' 'http://127.0.0.1:8101/webhooks/mollie?shop=ann'\\''s' -H 'content-type: application/x-www-form-urlencoded' -H 'user-agent: Mollie HTTP client' --data-raw 'id=tr_1'",
    );
});

test('a body starting with @ is copied as text, never as a file for curl to read', () => {
    const detail: WebhookDetail = { summary: summary(), headers: [], body: '@/Users/me/.ssh/id_ed25519', response_headers: [], response_body: '' };
    expect(Logic.curlCommand(detail, 'http://127.0.0.1:8101')).toBe("curl -X 'POST' 'http://127.0.0.1:8101/webhooks/mollie' --data-raw '@/Users/me/.ssh/id_ed25519'");
});

test('gives Mollie’s webhook address on an app’s own address', () => {
    expect(Logic.exampleUrl('https://x.trycloudflare.com/abc')).toBe('https://x.trycloudflare.com/abc/webhooks/mollie');
});

test('a hostile method stays one quoted word in the curl command', () => {
    const detail: WebhookDetail = { summary: summary({ method: "POST'$(touch /tmp/x)'" }), headers: [], body: '', response_headers: [], response_body: '' };
    expect(Logic.curlCommand(detail, 'http://127.0.0.1:8101')).toBe("curl -X 'POST'\\''$(touch /tmp/x)'\\''' 'http://127.0.0.1:8101/webhooks/mollie'");
});

test('the switch can turn a tunnel off while it is still starting', () => {
    expect(Logic.tunnelSwitch('starting', 'switch-on')).toEqual({ on: true, disabled: false });
    expect(Logic.tunnelSwitch('on', null)).toEqual({ on: true, disabled: false });
    expect(Logic.tunnelSwitch('off', 'switch-off')).toEqual({ on: false, disabled: true });
    expect(Logic.tunnelSwitch(undefined, null).disabled).toBe(true);
});

test('arrivals keep the list as long as the store keeps webhooks, newest first', () => {
    const list = [summary({ id: '2' }), summary({ id: '1' })];
    expect(Logic.withArrival(list, summary({ id: '3' }), 2).map((webhook) => webhook.id)).toEqual(['3', '2']);
    expect(Logic.withArrival(list, summary({ id: '2' }), 5).map((webhook) => webhook.id)).toEqual(['2', '1']);
    const full = Array.from({ length: Logic.MAX_KEPT }, (_, at) => summary({ id: String(at) }));
    expect(Logic.withArrival(full, summary({ id: 'new' }))).toHaveLength(Logic.MAX_KEPT);
});

test('a json body keeps ids too large for JavaScript to count exactly', () => {
    expect(Logic.readBody('{"id":9007199254740993}', 'application/json')).toStrictEqual({ kind: 'json', text: '{\n  "id": 9007199254740993\n}' });
});
