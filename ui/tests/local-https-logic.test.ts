import { expect, test } from 'vite-plus/test';
import { appAddress } from '../agents-logic.ts';
import { certificateRow, exampleAddress, OFF, stateText, testNamesRow } from '../local-https-logic.ts';
import type { LocalHttpsStatus } from '../rust/LocalHttpsStatus.ts';

const status = (fields: Partial<LocalHttpsStatus>): LocalHttpsStatus => ({ ...OFF, on: true, ...fields });

test('switched off, nothing but the switch is shown', () => {
    expect([stateText(OFF), certificateRow(OFF)]).toEqual([null, null]);
    expect(exampleAddress({ ...OFF, port: 9443 })).toBe('https://fix-login.localhost:9443');
});

test('the certificate can be trusted once it is there, and that taken away as long as it lasts', () => {
    expect(certificateRow(status({ state: 'needs_trust' }))).toMatchObject({ trusts: true });
    expect(certificateRow(status({ state: 'in_use', trusted: true }))).toMatchObject({ trusts: false });
    expect(certificateRow(status({ state: 'failed', trusted: true }))).toMatchObject({ trusts: false });
    expect(certificateRow({ ...OFF, trusted: true })).toMatchObject({ trusts: false });
});

test('.test addresses are offered unless another program needs them, and can always be turned off', () => {
    expect(testNamesRow(OFF)).toBeNull();
    expect(testNamesRow(status({}))).toMatchObject({ disabled: false });
    expect(testNamesRow(status({ test_problem: 'Herd is installed.' }))).toEqual({ help: 'Herd is installed.', disabled: true });
    expect(testNamesRow(status({ test_names: true, test_problem: 'Herd is installed.' }))).toMatchObject({ disabled: false });
    expect(exampleAddress(status({ test_names: true }))).toBe('https://fix-login.test');
    expect(appAddress({ app_url: 'https://fix-login.test', app_needs_restart: false })?.short).toBe('fix-login.test');
});

test('a problem is said whatever the state, and sign-in is never promised', () => {
    expect(stateText(status({ state: 'failed', problem: 'The port is taken.' }))).toMatchObject({ label: 'Not in use', help: 'The port is taken.', tone: 'error' });
    expect(stateText({ ...OFF, problem: 'macOS still trusts it.', trusted: true })).toMatchObject({ label: 'Still trusted' });
    expect(stateText(status({ state: 'in_use' }))?.help).toContain('may refuse');
});

test('an app shows its port, or its name over HTTPS, or that it needs a restart', () => {
    expect(appAddress({ app_url: null, app_needs_restart: false })).toBeNull();
    expect(appAddress({ app_url: 'http://127.0.0.1:8101', app_needs_restart: false })).toEqual({ short: ':8101', title: 'http://127.0.0.1:8101' });
    const https = 'https://fix-login.localhost:8443';
    expect(appAddress({ app_url: https, app_needs_restart: false })).toEqual({ short: 'fix-login.localhost', title: https });
    expect(appAddress({ app_url: https, app_needs_restart: true })).toEqual({ short: 'Needs a restart', title: `Restart the app to use ${https}` });
});
