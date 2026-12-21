// Pure helpers for the Browse drawer, which shows what's in Redis and MongoDB: no DOM, no
// Tauri, so they can be tested without a browser.
import { sizeText } from './database-logic.ts';
import { prettyJson } from './json-logic.ts';
import type { MongoDatabase } from './rust/MongoDatabase.ts';
import type { MongoDocuments } from './rust/MongoDocuments.ts';
import type { RedisDatabase } from './rust/RedisDatabase.ts';
import type { RedisValue } from './rust/RedisValue.ts';

/** A row in the drawer's first column: a Redis database or a MongoDB one. */
interface Place {
    id: string;
    label: string;
    detail: string;
    /** Empty ones are dimmed, so the ones with data stand out. */
    empty: boolean;
}

/** The tasks whose app uses which Redis database, as the agents' environments say. */
type RedisOwners = Map<number, string[]>;

/** Which tasks use which Redis database: each agent gets its own number. */
function redisOwners(agents: { title: string; env: { redis_db: number | null } }[]): RedisOwners {
    const owners: RedisOwners = new Map();
    for (const agent of agents) {
        const db = agent.env.redis_db;
        if (db === null) continue;
        owners.set(db, [...(owners.get(db) ?? []), agent.title]);
    }
    return owners;
}

function count(number: number, one: string, many: string): string {
    return `${number.toLocaleString('en-US')} ${number === 1 ? one : many}`;
}

/** Redis's databases 0–15, with how many keys and which task uses each. */
function redisPlaces(databases: RedisDatabase[], owners: RedisOwners): Place[] {
    return databases.map((database) => {
        const users = owners.get(database.index) ?? [];
        const keys = count(database.keys, 'key', 'keys');
        return {
            id: String(database.index),
            label: `Database ${database.index}`,
            detail: users.length ? `${keys} · ${users.join(', ')}` : keys,
            empty: database.keys === 0 && !users.length,
        };
    });
}

function mongoPlaces(databases: MongoDatabase[]): Place[] {
    return databases.map((database) => ({ id: database.name, label: database.name, detail: sizeText(database.size), empty: false }));
}

/** How long a key has left: -1 is for ever, -2 gone. */
function ttlText(ttl: number): string {
    if (ttl === -1) return '';
    if (ttl < 0) return 'Expired';
    if (ttl < 60) return `Expires in ${ttl}s`;
    if (ttl < 3600) return `Expires in ${Math.round(ttl / 60)} min`;
    if (ttl < 86_400) return `Expires in ${Math.round(ttl / 3600)} h`;
    return `Expires in ${Math.round(ttl / 86_400)} d`;
}

const KIND_NAMES: Record<string, string> = { string: 'String', list: 'List', hash: 'Hash', set: 'Set', zset: 'Sorted set', stream: 'Stream' };

/** A key's kind as people read it. */
function kindName(kind: string): string {
    return KIND_NAMES[kind] ?? kind;
}

/** The headings over a value's rows. */
function valueColumns(kind: string): string[] {
    switch (kind) {
        case 'list':
            return ['Index', 'Value'];
        case 'hash':
            return ['Field', 'Value'];
        case 'set':
            return ['Member'];
        case 'zset':
            return ['Member', 'Score'];
        case 'stream':
            return ['ID', 'Fields'];
        default:
            return [];
    }
}

/** The line over a value: its kind, its size, when it expires, and how much is shown. */
function valueSummary(value: RedisValue): string {
    const size = value.kind === 'string' ? count(value.length, 'byte', 'bytes') : count(value.length, 'item', 'items');
    const parts = [kindName(value.kind), size, ttlText(value.ttl), value.cut ? cutText(value) : ''];
    return parts.filter(Boolean).join(' · ');
}

/** How much of a value that is cut is shown: the first bytes or items, or the start of long items. */
function cutText(value: RedisValue): string {
    // Counted in UTF-8 bytes, as Redis counts a string's length.
    if (value.text !== null) return `First ${new TextEncoder().encode(value.text).length.toLocaleString('en-US')} bytes shown`;
    if (value.rows.length < value.length) return `First ${value.rows.length.toLocaleString('en-US')} shown`;
    return 'Long items shortened';
}

/** A string value, laid out when it's JSON, as caches and sessions often are. */
function prettyText(text: string): string {
    const trimmed = text.trim();
    if (!/^[[{]/.test(trimmed)) return text;
    return prettyJson(trimmed) ?? text;
}

/** Which page of a collection is shown: "1–50 of 120". */
function pageText(page: MongoDocuments): string {
    if (!page.total) return 'No documents';
    if (!page.documents.length) return `None past ${page.skip.toLocaleString('en-US')} of ${page.total.toLocaleString('en-US')}`;
    const last = page.skip + page.documents.length;
    if (page.skip === 0 && last >= page.total) return count(page.total, 'document', 'documents');
    return `${(page.skip + 1).toLocaleString('en-US')}–${last.toLocaleString('en-US')} of ${page.total.toLocaleString('en-US')}`;
}

/**
 * Where the previous and next pages start, or null when there isn't one. A page past the end,
 * as when documents were deleted since they were counted, has no next: it would be itself.
 */
function pages(page: MongoDocuments, size: number): { previous: number | null; next: number | null } {
    const end = page.skip + page.documents.length;
    return {
        previous: page.skip > 0 ? Math.max(0, page.skip - size) : null,
        next: page.documents.length > 0 && end < page.total ? end : null,
    };
}

export type { Place, RedisOwners };
export { redisOwners, redisPlaces, mongoPlaces, ttlText, kindName, valueColumns, valueSummary, prettyText, pageText, pages };
