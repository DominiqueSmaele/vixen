// The user's Claude accounts: their rows on the Claude Code card in Settings, and the menu a task
// the Claude limit stopped offers to go on on another one. Uses the helpers app.ts defines
// ($, call, closest, escapeHtml, invoke, listen, showDialog, toast).

import { $, call, closest, escapeHtml, invoke, listen, setView, showDialog, toast } from './app.ts';
import * as Accounts from './claude-accounts-logic.ts';
import { ContextMenu, type MenuEntry } from './context-menu.ts';
import type { AgentView } from './rust/AgentView.ts';
import type { ClaudeAccount } from './rust/ClaudeAccount.ts';
import type { ClaudeSignIn } from './rust/ClaudeSignIn.ts';
import { showRowOf } from './settings.ts';

const accountState = {
    accounts: [] as ClaudeAccount[],
    /** How each account is signed in; null until Claude Code was asked. */
    signIns: null as ClaudeSignIn[] | null,
    /** Tasks on their way to another account, with its name. */
    moving: new Map<string, string>(),
    /** The menu's accounts are being looked up. */
    asking: false,
};

/** Counts the asks for the sign-ins, so only the newest answer shows. */
let asked = 0;

/** The accounts as Vixen knows them, the default one first. */
const claudeAccounts = (): ClaudeAccount[] => accountState.accounts;

/** The name of the account a task is on its way to, if it is. */
const movingTo = (id: string): string | undefined => accountState.moving.get(id);

/** Tell the other views that the accounts, or a task on its way to one, changed. */
function announce(): void {
    window.dispatchEvent(new CustomEvent('vixen:claude-accounts-changed'));
}

function accountRowHtml(account: ClaudeAccount): string {
    const id = escapeHtml(account.id);
    const signIn = accountState.signIns?.find((known) => known.id === account.id);
    const button = (action: string, label: string) => `<button class="button button-ghost" type="button" data-account-action="${action}" data-account="${id}">${label}</button>`;
    return `
        <div class="claude-account" data-claude-account="${id}">
            <div class="settings-text">
                <div class="settings-label">${escapeHtml(account.name)}</div>
                <div class="settings-help">${escapeHtml(Accounts.accountStatus(account, signIn, Date.now() / 1000))}</div>
            </div>
            <div class="claude-account-actions">
                ${button('sign-in', signIn && !signIn.signed_in ? 'Sign in' : 'Sign in again')}
                ${account.id ? button('rename', 'Rename') + button('remove', 'Remove') : ''}
            </div>
        </div>`;
}

const listHtml = () => accountState.accounts.map(accountRowHtml).join('');

/** The accounts on the Claude Code card. */
function claudeAccountsHtml(): string {
    return `
        <div class="settings-row settings-row-stack" data-row="claude-accounts" data-words="claude account sign in login limit work personal">
            <div class="models-head">
                <div class="settings-text">
                    <div class="settings-label">Accounts</div>
                    <div class="settings-help">They share your settings, skills and plugins, not MCP servers or memory.</div>
                </div>
                <button class="button" type="button" data-account-action="add">Add account</button>
            </div>
            <div id="claude-accounts" data-unsearched>${listHtml()}</div>
        </div>`;
}

function drawAccounts(): void {
    const list = $('#claude-accounts');
    if (list) list.innerHTML = listHtml();
}

async function loadAccounts(): Promise<void> {
    accountState.accounts = await invoke<ClaudeAccount[]>('claude_accounts');
    drawAccounts();
    announce();
}

/** Ask Claude Code how each account is signed in. */
async function refreshSignIns(): Promise<void> {
    const ask = ++asked;
    const signIns = await call<ClaudeSignIn[]>('claude_sign_ins');
    if (ask !== asked) return;
    accountState.signIns = signIns;
    drawAccounts();
}

async function askName(title: string, body: string, label: string, value = ''): Promise<string | null> {
    const answer = await showDialog({
        title,
        body: `<p class="dialog-text">${escapeHtml(body)}</p>`,
        input: { value, placeholder: 'Work', maxLength: 40, spellcheck: false },
        actions: [
            { label: 'Cancel', value: null },
            { label, value: 'ok', className: 'button-primary' },
        ],
    });
    return answer ? (answer.value ?? '') : null;
}

async function addAccount(): Promise<void> {
    const name = await askName('Add a Claude account', 'Use an account of your own. You sign in through Claude Code in Terminal.', 'Add and sign in');
    if (name === null) return;
    // Listed even when Terminal couldn't open, to sign in from its row.
    await call('add_claude_account', { name }).finally(() => void refreshSignIns().catch(() => {}));
    toast('Finish in Terminal, then come back here.');
}

async function removeAccount(account: ClaudeAccount): Promise<void> {
    const agreed = await showDialog({
        title: `Remove “${account.name}”?`,
        body: '<p class="dialog-text">Claude Code signs out of it. Its conversations stay on this Mac.</p>',
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Remove', value: 'remove', className: 'button-danger' },
        ],
    });
    if (!agreed) return;
    const folder = await call<string>('remove_claude_account', { id: account.id });
    toast(`Removed “${account.name}”. Its conversations are in ${folder}.`);
}

async function act(action: string | undefined, id: string): Promise<void> {
    if (action === 'add') return addAccount();
    const account = accountState.accounts.find((known) => known.id === id);
    if (!account) return;
    if (action === 'remove') return removeAccount(account);
    if (action === 'rename') {
        const name = await askName(`Rename “${account.name}”`, 'Only Vixen shows this name.', 'Rename', account.name);
        if (name !== null) await call('rename_claude_account', { id, name });
        return;
    }
    await (id ? call('sign_in_to_claude_account', { id }) : call('sign_in_to_claude'));
    toast('Finish in Terminal, then come back here.');
}

async function continueOn(agent: AgentView, choice: Accounts.AccountChoice): Promise<void> {
    if (accountState.moving.has(agent.id)) return;
    accountState.moving.set(agent.id, choice.name);
    announce();
    try {
        await call('continue_on_account', { id: agent.id, account: choice.id });
    } finally {
        accountState.moving.delete(agent.id);
        announce();
    }
}

/** Open the menu of accounts a stopped task can go on on, under `button`. */
async function openAccountMenu(button: HTMLElement, agent: AgentView, agents: () => AgentView[]): Promise<void> {
    if (accountState.asking) return;
    const box = button.getBoundingClientRect();
    accountState.asking = true;
    try {
        await refreshSignIns();
    } finally {
        accountState.asking = false;
    }
    // Opened another task, or this one went on, while Claude Code answered.
    if (!$('[data-action="other-account"]') || !agents().some((now) => now.id === agent.id && now.limit_wait)) return;
    const choices = Accounts.accountChoices(agent, agents(), accountState.accounts, accountState.signIns ?? []);
    const items: MenuEntry[] = choices.map((choice) => ({ label: choice.label, disabled: choice.disabled, run: () => continueOn(agent, choice) }));
    ContextMenu.open(box.left, box.bottom + 4, [
        { label: choices.length ? 'The task’s background commands stop.' : 'No other account is signed in.', note: true },
        ...items,
        ContextMenu.SEPARATOR,
        { label: 'Manage Accounts…', run: showAccounts },
    ]);
}

/** Open the Claude Code card in Settings, where the accounts are. */
function showAccounts(): void {
    setView('settings');
    showRowOf('providers', 'claude_code');
    void refreshSignIns().catch(() => {});
}

async function initClaudeAccounts(): Promise<void> {
    document.addEventListener('click', (event) => {
        const button = closest(event, '[data-account-action]');
        if (button) void act(button.dataset.accountAction, button.dataset.account ?? '').catch(() => {});
    });
    // Back from signing in, in Terminal and the browser.
    window.addEventListener('focus', () => {
        if ($('#claude-accounts')) void refreshSignIns().catch(() => {});
    });
    await listen<ClaudeAccount[]>('claude-accounts-changed', ({ payload }) => {
        accountState.accounts = payload;
        drawAccounts();
        announce();
    });
    await loadAccounts();
}

export { claudeAccounts, claudeAccountsHtml, initClaudeAccounts, movingTo, openAccountMenu, refreshSignIns };
