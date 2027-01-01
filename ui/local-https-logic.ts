// What Settings says about the HTTPS addresses of tasks' apps. No DOM and no Tauri, so it's tested without a browser.

import type { LocalHttpsStatus } from './rust/LocalHttpsStatus.ts';

/** Until Vixen says otherwise, as it is when nobody switched it on. */
export const OFF: LocalHttpsStatus = {
    on: false,
    port: 8443,
    state: 'off',
    problem: null,
    trusted: false,
    test_names: false,
    test_problem: null,
    replaces_names: false,
    names_left: false,
};

/** What Vixen is doing at the user's request: macOS may be asking them something. */
export type Busy = 'switch' | 'port' | 'trust' | 'names' | null;

/** The row about the certificate: what it says, and what its button does. */
export interface CertificateRow {
    help: string;
    button: string;
    /** The button trusts the certificate; otherwise it takes the trust away. */
    trusts: boolean;
}

/** An address as it looks with the chosen port. */
export const exampleAddress = (status: LocalHttpsStatus): string => (status.test_names ? 'https://fix-login.test' : `https://fix-login.localhost:${status.port}`);

/** The row that has names end in `.test`; null while there are no HTTPS addresses. */
export function testNamesRow(status: LocalHttpsStatus): { help: string; disabled: boolean } | null {
    if (!status.on) return null;
    // Turning them off always works.
    if (status.test_names) return { help: 'Your Mac sends all .test names to Vixen.', disabled: false };
    if (status.test_problem) return { help: status.test_problem, disabled: true };
    return { help: 'Such as https://fix-login.test, without a port. macOS asks for your password.', disabled: false };
}

/** How the addresses are, beside the help; empty when the switch says enough. */
export function stateText(status: LocalHttpsStatus): { label: string; help: string; tone: 'ok' | 'warning' | 'error' } | null {
    if (status.problem) return { label: status.on ? 'Not in use' : 'Still trusted', help: status.problem, tone: 'error' };
    switch (status.state) {
        case 'in_use':
            return { label: 'In use', help: 'Restart running apps to use them. Sign-in services may refuse local names.', tone: 'ok' };
        case 'needs_trust':
            return { label: 'Not in use yet', help: 'Apps keep their plain addresses until you trust the certificate.', tone: 'warning' };
        case 'starting':
            return { label: 'Starting…', help: 'Apps keep their addresses meanwhile.', tone: 'warning' };
        case 'off':
        case 'failed':
            return null;
    }
}

/** The certificate's row; null while there's nothing to trust or to take away. */
export function certificateRow(status: LocalHttpsStatus): CertificateRow | null {
    if (status.state === 'needs_trust') {
        return { help: 'macOS asks you to trust a certificate that only works for .localhost and .test names.', button: 'Trust Certificate…', trusts: true };
    }
    return status.trusted ? { help: 'Your Mac trusts it, for .localhost and .test names only.', button: 'Remove Trust…', trusts: false } : null;
}
