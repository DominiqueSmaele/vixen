// The Databases drawer: a MySQL or PostgreSQL server's databases, opening them in a database
// app, and snapshots to put a database back the way it was.
import { call, closest, escapeHtml, need, relativeTime, showDialog, state, toast } from './app.ts';
import * as Logic from './database-logic.ts';
import type { DatabaseView } from './rust/DatabaseView.ts';

const icons = {
    database: '<svg viewBox="0 0 24 24"><ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6"/><path d="M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"/></svg>',
    camera: '<svg viewBox="0 0 24 24"><path d="M4 8h3l2-3h6l2 3h3v11H4z"/><circle cx="12" cy="13" r="3.5"/></svg>',
    open: '<svg viewBox="0 0 24 24"><path d="M14 4h6v6M20 4l-9 9M18 14v5H5V6h5"/></svg>',
    trash: '<svg viewBox="0 0 24 24"><path d="M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/></svg>',
};

/** The server whose databases are shown, and the slow tasks running on each database, by `serverId:name`. */
const drawer: { serviceId: string | null; databases: DatabaseView[]; busy: Map<string, 'snapshot' | 'restore' | 'drop'> } = { serviceId: null, databases: [], busy: new Map() };

/** What a database is busy with, on the server shown. */
function busyWith(name: string): 'snapshot' | 'restore' | 'drop' | undefined {
    return drawer.busy.get(`${drawer.serviceId}:${name}`);
}

function serviceName(): string {
    return state.services.find((service) => service.id === drawer.serviceId)?.name ?? 'Database';
}

async function openDatabases(id: string): Promise<void> {
    drawer.serviceId = id;
    drawer.databases = [];
    need('#db-title').textContent = `${serviceName()} databases`;
    need('#db-subtitle').textContent = 'Loading…';
    need('#db-list').innerHTML = '';
    need('#drawer-backdrop').hidden = false;
    need('#db-drawer').classList.add('open');
    need('#db-drawer').setAttribute('aria-hidden', 'false');
    await refresh();
}

function closeDatabases(): void {
    if (!drawer.serviceId) return;
    drawer.serviceId = null;
    need('#db-drawer').classList.remove('open');
    need('#db-drawer').setAttribute('aria-hidden', 'true');
    if (!state.logServiceId) need('#drawer-backdrop').hidden = true;
}

async function refresh(): Promise<void> {
    const id = drawer.serviceId;
    if (!id) return;
    let databases: DatabaseView[];
    try {
        databases = await call<DatabaseView[]>('list_databases', { id });
    } catch {
        if (drawer.serviceId === id) need('#db-subtitle').textContent = `Start ${serviceName()} to see its databases.`;
        return;
    }
    // Another server's drawer may have opened meanwhile.
    if (drawer.serviceId !== id) return;
    drawer.databases = databases;
    render();
}

function render(): void {
    const summary = Logic.databasesSummary(drawer.databases);
    need('#db-subtitle').textContent = drawer.databases.length ? summary : '';
    if (!drawer.databases.length) {
        need('#db-list').innerHTML = `<div class="empty"><div class="empty-icon">${icons.database}</div><div>${escapeHtml(summary)}</div></div>`;
        return;
    }
    need('#db-list').innerHTML = drawer.databases
        .map((database) => {
            const name = escapeHtml(database.name);
            const live = database.size !== null;
            const busy = busyWith(database.name);
            const snapshots = database.snapshots
                .map(
                    (snapshot) => `
                    <div class="db-snapshot">
                        <span title="${escapeHtml(snapshot.taken_at)}">${escapeHtml(relativeTime(snapshot.taken_at))} · ${escapeHtml(Logic.sizeText(snapshot.size))}</span>
                        <button class="button button-ghost" data-restore="${escapeHtml(snapshot.id)}" data-name="${name}" ${busy ? 'disabled' : ''}>Restore</button>
                        <button class="icon-button" data-delete-snapshot="${escapeHtml(snapshot.id)}" data-name="${name}" title="Delete snapshot" ${busy ? 'disabled' : ''}>${icons.trash}</button>
                    </div>`,
                )
                .join('');
            return `
                <div class="db-row">
                    <div class="db-head">
                        <div class="db-text">
                            <div class="db-name">${name}</div>
                            <div class="db-detail">${escapeHtml(busy ? (busy === 'snapshot' ? 'Taking a snapshot…' : busy === 'drop' ? 'Deleting…' : 'Restoring…') : Logic.databaseDetail(database))}</div>
                        </div>
                        ${
                            live
                                ? `<button class="icon-button" data-open="${name}" title="Open in a database app">${icons.open}</button>
                                   <button class="button button-ghost" data-snapshot="${name}" ${busy ? 'disabled' : ''}>${icons.camera} Snapshot</button>
                                   <button class="icon-button danger" data-drop="${name}" title="Delete database" ${busy ? 'disabled' : ''}>${icons.trash}</button>`
                                : ''
                        }
                    </div>
                    ${snapshots ? `<div class="db-snapshots">${snapshots}</div>` : ''}
                </div>`;
        })
        .join('');
}

/** Run a slow database task with its row showing what's happening. */
async function runBusy(task: 'snapshot' | 'restore' | 'drop', id: string, name: string, work: () => Promise<unknown>): Promise<boolean> {
    const key = `${id}:${name}`;
    // Its buttons are disabled meanwhile; a click that lands before they're drawn so does nothing.
    if (drawer.busy.has(key)) return false;
    drawer.busy.set(key, task);
    if (drawer.serviceId === id) render();
    try {
        await work();
        return true;
    } catch {
        return false;
    } finally {
        drawer.busy.delete(key);
        await refresh();
    }
}

async function createDatabase(): Promise<void> {
    const id = drawer.serviceId;
    if (!id) return;
    const result = await showDialog({
        title: `New ${serviceName()} database`,
        body: 'Letters, numbers, - and _.',
        input: { placeholder: 'my_app', spellcheck: false },
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Create', value: 'create', className: 'button-primary' },
        ],
    });
    if (!result?.value) return;
    toast(await call<string>('create_database', { id, name: result.value.trim() }));
    await refresh();
}

async function restore(name: string, snapshot: string): Promise<void> {
    const taken = drawer.databases.find((database) => database.name === name)?.snapshots.find((candidate) => candidate.id === snapshot)?.taken_at;
    const confirmed = await showDialog({
        title: `Restore ${name}?`,
        body: `${escapeHtml(name)} goes back to how it was ${escapeHtml(taken ? relativeTime(taken) : 'then')}. Its current data is replaced.`,
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Restore', value: 'restore', className: 'button-danger' },
        ],
    });
    if (!confirmed || !drawer.serviceId) return;
    const id = drawer.serviceId;
    if (await runBusy('restore', id, name, () => call('restore_snapshot', { id, name, snapshot }))) toast(`Restored ${name}.`);
}

async function drop(name: string): Promise<void> {
    const confirmed = await showDialog({
        title: `Delete ${name}?`,
        body: `Its snapshots are kept.`,
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Delete', value: 'delete', className: 'button-danger' },
        ],
    });
    if (!confirmed || !drawer.serviceId) return;
    const id = drawer.serviceId;
    await runBusy('drop', id, name, () => call('drop_database', { id, name }));
}

function initDatabases(): void {
    need('#db-drawer').addEventListener('click', (event) => {
        const target = closest(event, 'button');
        const id = drawer.serviceId;
        if (!target || !id) return;
        const data = target.dataset;
        if (target.id === 'db-close') closeDatabases();
        if (target.id === 'db-new') void createDatabase().catch(() => {});
        if (target.id === 'db-open-server') void call('open_database', { id }).catch(() => {});
        if (data.open) void call('open_database', { id, name: data.open }).catch(() => {});
        if (data.snapshot) {
            const name = data.snapshot;
            void runBusy('snapshot', id, name, () => call('take_snapshot', { id, name }));
        }
        if (data.restore && data.name) void restore(data.name, data.restore);
        if (data.deleteSnapshot && data.name) {
            const [name, snapshot] = [data.name, data.deleteSnapshot];
            void call('delete_snapshot', { id, name, snapshot })
                .then(refresh)
                .catch(() => {});
        }
        if (data.drop) void drop(data.drop);
    });
    need('#drawer-backdrop').addEventListener('click', closeDatabases);
    document.addEventListener('keydown', (event) => {
        if (event.key === 'Escape' && need('#dialog').hidden) closeDatabases();
    });
}

export { initDatabases, openDatabases };
