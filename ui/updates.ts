// Vixen's own updates: the notice in the sidebar, above its footer, once a newer Vixen has
// downloaded, and the restart that installs it. The Settings page shows the rest (the
// automatic checks and Check Now) and uses `restartToUpdate` and `updateState` from here.
// Uses the helpers app.ts defines (need, closest, call, invoke, listen, toast, escapeHtml, showDialog).

import { agentState } from './agents.ts';
import { call, closest, escapeHtml, invoke, listen, need, showDialog, toast } from './app.ts';
import { ContextMenu } from './context-menu.ts';
import type { ReadyUpdate } from './rust/ReadyUpdate.ts';
import type { UpdateStatus } from './rust/UpdateStatus.ts';
import * as Updates from './updates-logic.ts';

type UpdatesState = {
    status: UpdateStatus | null;
    /** The restart was asked for and the update is being put in place. */
    restarting: boolean;
};

const updateState: UpdatesState = { status: null, restarting: false };

const updateIcon = '<svg viewBox="0 0 24 24"><path d="M12 4v11m0 0-4-4m4 4 4-4M5 20h14"/></svg>';

function renderUpdateNotice(): void {
    const element = need('#update-notice');
    const notice = Updates.updateNotice(updateState.status, updateState.restarting);
    element.hidden = !notice;
    if (!notice) {
        element.innerHTML = '';
        return;
    }
    element.title = notice.tooltip;
    element.innerHTML = `
        <span class="update-notice-icon">${updateIcon}</span>
        <span class="update-notice-text">${escapeHtml(notice.text)}</span>
        <button type="button" class="link-button" data-update-restart ${notice.busy ? 'disabled' : ''}>${escapeHtml(notice.button)}</button>`;
}

/** Tell the Settings page the update status changed. */
function announce(): void {
    renderUpdateNotice();
    window.dispatchEvent(new CustomEvent('vixen:update-changed'));
}

/** Install the downloaded update and restart into it, after a warning when agents are working. */
async function restartToUpdate(): Promise<void> {
    if (updateState.restarting || !updateState.status?.ready) return;
    const warning = Updates.restartWarning(Updates.busyAgents(agentState.agents.map((agent) => agent.status)));
    if (warning) {
        const result = await showDialog({
            title: `Restart to update to Vixen ${updateState.status.ready.version}?`,
            body: `<p class="dialog-text">${escapeHtml(warning)}</p>`,
            actions: [
                { label: 'Cancel', value: null },
                { label: 'Restart to Update', value: 'restart', className: 'button-primary' },
            ],
        });
        if (!result) return;
    }
    updateState.restarting = true;
    announce();
    try {
        await call('install_update');
    } catch {
        updateState.restarting = false;
        announce();
    }
}

async function initUpdates(): Promise<void> {
    need('#update-notice').addEventListener('click', (event) => {
        if (closest(event, '[data-update-restart]')) void restartToUpdate();
    });
    await listen<ReadyUpdate>('update-ready', ({ payload }) => {
        if (updateState.status) updateState.status.ready = payload;
        announce();
    });
    await listen<UpdateStatus>('update-status', ({ payload }) => {
        updateState.status = payload;
        announce();
    });
    await listen<string>('update-failed', ({ payload }) => toast(payload, 'error'));
    await refreshUpdateStatus();
}

/** Ask Rust what's downloaded and downloading, for instance right after Check Now. */
async function refreshUpdateStatus(): Promise<void> {
    updateState.status = await invoke<UpdateStatus>('update_status');
    announce();
}

ContextMenu.register('#update-notice', () => [{ label: 'Restart to Update', disabled: updateState.restarting, run: () => restartToUpdate() }]);

export { initUpdates, refreshUpdateStatus, restartToUpdate, updateState };
