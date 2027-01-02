// The HTTPS addresses of tasks' apps in Settings: the switch, the port, and trusting the certificate.
// Uses call, listen, toast and the other helpers from app.ts.

import { $, call, closest, escapeHtml, invoke, listen, redrawKeepingTyped, showDialog, toast } from './app.ts';
import * as Logic from './local-https-logic.ts';
import type { LocalHttpsStatus } from './rust/LocalHttpsStatus.ts';
import * as Settings from './settings-logic.ts';
import { settingsRedrawn } from './settings-search.ts';
import { rowHtml, sectionHtml } from './settings.ts';

const https: { status: LocalHttpsStatus; busy: Logic.Busy } = { status: Logic.OFF, busy: null };

export function localHttpsSectionHtml(): string {
    const { status, busy } = https;
    const state = Logic.stateText(status);
    const certificate = Logic.certificateRow(status);
    const testNames = Logic.testNamesRow(status);
    const disabled = busy ? 'disabled' : '';
    const rows = [
        rowHtml(
            'HTTPS addresses',
            `Each project and task gets its own, such as <span class="mono">${escapeHtml(Logic.exampleAddress(status))}</span>.`,
            `<button class="toggle ${status.on ? 'on' : ''}" type="button" role="switch" aria-label="HTTPS addresses" aria-checked="${status.on}" data-https-switch ${disabled}><span></span></button>`,
            { words: 'ssl tls secure cookies subdomain localhost certificate oauth' },
        ),
    ];
    if (state) {
        rows.push(rowHtml('Status', escapeHtml(state.help), `<span class="status-text ${state.tone}" role="status"><span class="dot"></span>${escapeHtml(state.label)}</span>`));
    }
    if (certificate) {
        rows.push(
            rowHtml(
                'Certificate',
                escapeHtml(certificate.help),
                `<button class="button ${certificate.trusts ? 'button-primary' : ''}" type="button" data-https-trust="${certificate.trusts}" ${disabled}>${escapeHtml(busy === 'trust' ? 'Waiting for macOS…' : certificate.button)}</button>`,
            ),
        );
    }
    if (testNames) {
        rows.push(
            rowHtml(
                '.test addresses',
                escapeHtml(testNames.help),
                `<button class="toggle ${status.test_names ? 'on' : ''}" type="button" role="switch" aria-label=".test addresses" aria-checked="${status.test_names}" data-https-test-names ${testNames.disabled ? 'disabled' : disabled}><span></span></button>`,
                { words: 'domain dns herd valet resolver' },
            ),
        );
    }
    if (status.names_left) {
        rows.push(
            rowHtml(
                '.test names',
                'Your Mac still sends them to Vixen, which doesn’t use them.',
                `<button class="button" type="button" data-https-names-remove ${disabled}>Remove…</button>`,
            ),
        );
    }
    // Names under .test have the port browsers use by themselves.
    if (status.on && !status.test_names) {
        rows.push(
            rowHtml(
                'HTTPS port',
                'The same for every task.',
                `<form class="inline-form" id="https-port-form">
                     <input type="text" inputmode="numeric" class="input input-port" id="https-port" aria-label="HTTPS port" value="${status.port}" spellcheck="false">
                     <button class="button" type="submit" ${disabled}>Apply</button>
                 </form>`,
            ),
        );
    }
    return sectionHtml('Addresses', rows.join(''), 'settings-local-https');
}

/** Draw it again, without losing a port that's being typed. */
function redraw(): void {
    const section = $('#settings-local-https');
    if (section) redrawKeepingTyped(section, localHttpsSectionHtml());
    settingsRedrawn();
}

function take(status: LocalHttpsStatus): void {
    if (JSON.stringify(status) === JSON.stringify(https.status)) return;
    https.status = status;
    redraw();
}

/** Ask how the addresses are; Vixen looks again whether they work, and tells when that changed. */
export async function refreshLocalHttps(): Promise<void> {
    take(await invoke<LocalHttpsStatus>('local_https_status'));
}

/** Have Vixen change something, one thing at a time. */
async function change(busy: Logic.Busy, ask: () => Promise<LocalHttpsStatus>): Promise<void> {
    if (https.busy) return;
    https.busy = busy;
    redraw();
    try {
        https.status = await ask();
    } catch {
        // call() showed why, and the event how things are now.
    } finally {
        https.busy = null;
        redraw();
    }
}

const switchTo = (on: boolean, port: number, testNames = https.status.test_names, replace = false) => call<LocalHttpsStatus>('set_local_https', { on, port, testNames, replace });

/** Have names end in `.test`, or not. Another program's file is only replaced once the user says so. */
async function switchTestNames(): Promise<void> {
    const { port, test_names: used, replaces_names: replaces } = https.status;
    if (!used && replaces) {
        const agreed = await showDialog({
            title: 'Replace the old .test setting?',
            body: '<p>Another program left <span class="mono">/etc/resolver/test</span> on your Mac. Nothing answers there now. Vixen replaces that file.</p>',
            actions: [
                { label: 'Cancel', value: null },
                { label: 'Replace', value: 'replace', className: 'button-primary' },
            ],
        });
        if (!agreed) return;
    }
    await change('names', () => switchTo(true, port, !used, replaces));
}

async function applyPort(): Promise<void> {
    const port = Settings.parsePort($<HTMLInputElement>('#https-port')?.value);
    if (port === null) return toast(Settings.PORT_PROBLEM, 'error');
    if (port === https.status.port && https.status.state !== 'failed') return;
    await change('port', () => switchTo(true, port));
}

export async function initLocalHttps(): Promise<void> {
    document.addEventListener('click', (event) => {
        const button = closest(event, 'button');
        if (button?.dataset.httpsSwitch !== undefined) void change('switch', () => switchTo(!https.status.on, https.status.port));
        else if (button?.dataset.httpsTestNames !== undefined) void switchTestNames();
        else if (button?.dataset.httpsNamesRemove !== undefined) void change('names', () => call<LocalHttpsStatus>('remove_test_names'));
        else if (button?.dataset.httpsTrust) {
            const trust = button.dataset.httpsTrust === 'true';
            void change('trust', () => call<LocalHttpsStatus>('trust_local_https', { trust }));
        }
    });
    document.addEventListener('submit', (event) => {
        if (!closest(event, '#https-port-form')) return;
        event.preventDefault();
        void applyPort();
    });
    await listen<LocalHttpsStatus>('local-https-changed', ({ payload }) => take(payload));
    await refreshLocalHttps();
}
