// The Browse drawer: what's in Redis (databases 0–15, their keys and values) and MongoDB
// (databases, collections, documents), for debugging an app without another tool.
import { agentState } from './agents.ts';
import { call, closest, escapeHtml, need, state } from './app.ts';
import * as Logic from './browse-logic.ts';
import type { MongoCollection } from './rust/MongoCollection.ts';
import type { MongoDatabase } from './rust/MongoDatabase.ts';
import type { MongoDocuments } from './rust/MongoDocuments.ts';
import type { RedisDatabase } from './rust/RedisDatabase.ts';
import type { RedisKeys } from './rust/RedisKeys.ts';
import type { RedisValue } from './rust/RedisValue.ts';

/** A page of documents, as many as Rust's `browse::PAGE`. */
const PAGE = 50;

/** Shown in place of what couldn't be read; a toast says why. */
const UNREAD = 'Vixen couldn’t read this. Refresh to see what’s there now.';

interface Item {
    /** What opens it: a Redis key's bytes in base64, or a collection's name. */
    id: string;
    name: string;
    detail: string;
}

type View = { kind: 'value'; value: RedisValue } | { kind: 'documents'; page: MongoDocuments } | { kind: 'message'; text: string };

const drawer: {
    serviceId: string | null;
    kind: 'redis' | 'mongodb';
    places: Logic.Place[];
    place: string | null;
    items: Item[];
    more: boolean;
    /** The id of the item that is open. */
    item: string | null;
    view: View;
    pattern: string;
    /** Counts requests, so an answer that comes back after a newer click is dropped. */
    request: number;
} = { serviceId: null, kind: 'redis', places: [], place: null, items: [], more: false, item: null, view: { kind: 'message', text: '' }, pattern: '', request: 0 };

function serviceName(): string {
    return state.services.find((service) => service.id === drawer.serviceId)?.name ?? 'Service';
}

/** Ask the open service something, giving back null when the drawer moved on meanwhile or it failed. */
async function latest<T>(ask: (id: string) => Promise<T>): Promise<T | null> {
    const id = drawer.serviceId;
    if (!id) return null;
    const request = ++drawer.request;
    try {
        const answer = await ask(id);
        return drawer.serviceId === id && drawer.request === request ? answer : null;
    } catch {
        return null;
    }
}

async function openBrowser(id: string): Promise<void> {
    const service = state.services.find((candidate) => candidate.id === id);
    if (!service || (service.kind !== 'redis' && service.kind !== 'mongodb')) return;
    Object.assign(drawer, { serviceId: id, kind: service.kind, places: [], place: null, items: [], more: false, item: null, pattern: '' });
    drawer.view = { kind: 'message', text: 'Loading…' };
    need('#browse-title').textContent = `Browse ${service.name}`;
    need<HTMLInputElement>('#browse-filter').value = '';
    need('#browse-filter-row').hidden = drawer.kind !== 'redis';
    need('#drawer-backdrop').hidden = false;
    need('#browse-drawer').classList.add('open');
    need('#browse-drawer').setAttribute('aria-hidden', 'false');
    render();
    await loadPlaces();
}

function closeBrowser(): void {
    if (!drawer.serviceId) return;
    drawer.serviceId = null;
    drawer.request++;
    need('#browse-drawer').classList.remove('open');
    need('#browse-drawer').setAttribute('aria-hidden', 'true');
    if (!state.logServiceId && !need('#db-drawer').classList.contains('open')) need('#drawer-backdrop').hidden = true;
}

/** Say that `request` couldn't be read, unless the drawer moved on. What was read before stays. */
function showUnread(request: number): void {
    if (drawer.request !== request || !drawer.serviceId || drawer.items.length) return;
    drawer.view = { kind: 'message', text: UNREAD };
    render();
}

/** The databases, then the first one with something in it. */
async function loadPlaces(): Promise<void> {
    const request = drawer.request + 1;
    if (drawer.kind === 'redis') {
        const databases = await latest((id) => call<RedisDatabase[]>('redis_databases', { id }));
        if (!databases) return showUnread(request);
        drawer.places = Logic.redisPlaces(databases, Logic.redisOwners(agentState.agents));
    } else {
        const databases = await latest((id) => call<MongoDatabase[]>('mongo_databases', { id }));
        if (!databases) return showUnread(request);
        drawer.places = Logic.mongoPlaces(databases);
    }
    const kept = drawer.places.find((place) => place.id === drawer.place);
    const first = kept ?? drawer.places.find((place) => !place.empty) ?? drawer.places[0];
    if (!first) {
        drawer.view = { kind: 'message', text: `${serviceName()} has no databases yet. They appear once your app stores something.` };
        render();
        return;
    }
    await choosePlace(first.id);
}

async function choosePlace(place: string): Promise<void> {
    if (drawer.place !== place) {
        // Another database's items are never listed, or opened, as this one's.
        Object.assign(drawer, { item: null, items: [], more: false });
        drawer.view = { kind: 'message', text: 'Loading…' };
    }
    drawer.place = place;
    render();
    await loadItems();
}

async function loadItems(): Promise<void> {
    const place = drawer.place;
    if (place === null) return;
    const request = drawer.request + 1;
    if (drawer.kind === 'redis') {
        const keys = await latest((id) => call<RedisKeys>('redis_keys', { id, db: Number(place), pattern: drawer.pattern }));
        if (!keys) return showUnread(request);
        drawer.items = keys.keys.map((key) => ({ id: key.key, name: key.name, detail: [Logic.kindName(key.kind), Logic.ttlText(key.ttl)].filter(Boolean).join(' · ') }));
        drawer.more = keys.more;
    } else {
        const collections = await latest((id) => call<MongoCollection[]>('mongo_collections', { id, db: place }));
        if (!collections) return showUnread(request);
        drawer.items = collections.map((collection) => ({
            id: collection.name,
            name: collection.name,
            detail: `${collection.count.toLocaleString('en-US')} ${collection.count === 1 ? 'document' : 'documents'}`,
        }));
        drawer.more = false;
    }
    if (drawer.item && drawer.items.some((item) => item.id === drawer.item)) {
        // Refreshed on the page it was on, not back on the first.
        await chooseItem(drawer.item, drawer.view.kind === 'documents' ? drawer.view.page.skip : 0);
        return;
    }
    drawer.item = null;
    drawer.view = { kind: 'message', text: emptyText() };
    render();
}

/** The name of the item that is open. */
function openName(): string {
    return drawer.items.find((item) => item.id === drawer.item)?.name ?? drawer.item ?? '';
}

function emptyText(): string {
    if (drawer.kind === 'mongodb') return drawer.items.length ? 'Pick a collection to see its documents.' : 'This database has no collections.';
    if (drawer.items.length) return 'Pick a key to see its value.';
    return drawer.pattern ? 'No keys match that pattern.' : 'This database has no keys.';
}

async function chooseItem(item: string, skip = 0): Promise<void> {
    const place = drawer.place;
    if (place === null) return;
    // What's open stays while it's read again, but never shows under another item's name.
    if (drawer.item !== item) drawer.view = { kind: 'message', text: 'Loading…' };
    drawer.item = item;
    render();
    const request = drawer.request + 1;
    if (drawer.kind === 'redis') {
        const value = await latest((id) => call<RedisValue>('redis_value', { id, db: Number(place), key: item }));
        if (value) drawer.view = { kind: 'value', value };
        else if (drawer.request === request) drawer.view = { kind: 'message', text: UNREAD };
    } else {
        const page = await latest((id) => call<MongoDocuments>('mongo_documents', { id, db: place, collection: item, skip }));
        if (page) drawer.view = { kind: 'documents', page };
        else if (drawer.request === request && drawer.view.kind === 'documents') return;
        else if (drawer.request === request) drawer.view = { kind: 'message', text: UNREAD };
    }
    render();
}

function placesHtml(): string {
    return `<div class="browse-heading">Databases</div>${drawer.places
        .map(
            (place) => `
            <button type="button" class="browse-row ${place.id === drawer.place ? 'selected' : ''} ${place.empty ? 'quiet' : ''}" data-place="${escapeHtml(place.id)}" title="${escapeHtml(`${place.label}: ${place.detail}`)}">
                <span class="browse-name">${escapeHtml(place.label)}</span>
                <span class="browse-detail">${escapeHtml(place.detail)}</span>
            </button>`,
        )
        .join('')}`;
}

function itemsHtml(): string {
    const rows = drawer.items
        .map(
            (item) => `
            <button type="button" class="browse-row ${item.id === drawer.item ? 'selected' : ''}" data-item="${escapeHtml(item.id)}" title="${escapeHtml(item.name)}">
                <span class="browse-name">${escapeHtml(item.name)}</span>
                <span class="browse-detail">${escapeHtml(item.detail)}</span>
            </button>`,
        )
        .join('');
    const more = drawer.more ? `<div class="browse-note">Only the first ${drawer.items.length} keys are listed. Narrow them with a pattern.</div>` : '';
    return `<div class="browse-heading">${drawer.kind === 'redis' ? 'Keys' : 'Collections'}</div>${rows}${more}`;
}

function viewHtml(): string {
    const view = drawer.view;
    if (view.kind === 'message') return `<div class="browse-empty">${escapeHtml(view.text)}</div>`;
    if (view.kind === 'value') {
        const value = view.value;
        const head = `<div class="browse-view-head"><div class="browse-view-title">${escapeHtml(openName())}</div><div class="browse-detail">${escapeHtml(Logic.valueSummary(value))}</div></div>`;
        if (value.text !== null) return `${head}<pre class="browse-text">${escapeHtml(Logic.prettyText(value.text))}</pre>`;
        const columns = Logic.valueColumns(value.kind);
        const header = columns.map((column) => `<th>${escapeHtml(column)}</th>`).join('');
        const rows = value.rows.map((row) => `<tr>${row.map((cell) => `<td>${escapeHtml(cell)}</td>`).join('')}</tr>`).join('');
        return `${head}<table class="browse-table"><thead><tr>${header}</tr></thead><tbody>${rows}</tbody></table>`;
    }
    const { page } = view;
    const { previous, next } = Logic.pages(page, PAGE);
    const pager = `
        <div class="browse-view-head">
            <div><div class="browse-view-title">${escapeHtml(openName())}</div><div class="browse-detail" id="browse-page">${escapeHtml(Logic.pageText(page))}</div></div>
            <div class="toolbar">
                <button type="button" class="button button-ghost" data-skip="${previous ?? ''}" ${previous === null ? 'disabled' : ''}>Previous</button>
                <button type="button" class="button button-ghost" data-skip="${next ?? ''}" ${next === null ? 'disabled' : ''}>Next</button>
            </div>
        </div>`;
    return pager + page.documents.map((document) => `<pre class="browse-text browse-document">${escapeHtml(document)}</pre>`).join('');
}

function render(): void {
    if (!drawer.serviceId) return;
    const place = drawer.places.find((candidate) => candidate.id === drawer.place);
    need('#browse-subtitle').textContent = place ? `${place.label} · ${place.detail}` : 'Read only: change data in your app or a database app.';
    need('#browse-places').innerHTML = placesHtml();
    need('#browse-items').innerHTML = itemsHtml();
    need('#browse-view').innerHTML = viewHtml();
}

function initBrowser(): void {
    let typing: ReturnType<typeof setTimeout> | undefined;
    need('#browse-drawer').addEventListener('click', (event) => {
        const target = closest(event, 'button');
        const id = drawer.serviceId;
        if (!target || !id) return;
        const data = target.dataset;
        if (target.id === 'browse-close') closeBrowser();
        if (target.id === 'browse-refresh') void loadPlaces();
        if (target.id === 'browse-open') void call('open_database', { id }).catch(() => {});
        if (data.place !== undefined) void choosePlace(data.place);
        if (data.item !== undefined) void chooseItem(data.item);
        if (data.skip && drawer.item) void chooseItem(drawer.item, Number(data.skip));
    });
    need('#browse-filter').addEventListener('input', (event) => {
        const field = event.target as HTMLInputElement;
        clearTimeout(typing);
        typing = setTimeout(() => {
            drawer.pattern = field.value;
            void loadItems();
        }, 250);
    });
    need('#drawer-backdrop').addEventListener('click', closeBrowser);
    document.addEventListener('keydown', (event) => {
        if (event.key === 'Escape' && need('#dialog').hidden) closeBrowser();
    });
}

export { initBrowser, openBrowser };
