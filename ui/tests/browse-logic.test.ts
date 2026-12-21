import { expect, test } from 'vitest';
import * as Browse from '../browse-logic.ts';

const agents = [
    { title: 'Fix the checkout', env: { redis_db: 3 } },
    { title: 'Add a feed', env: { redis_db: null } },
    { title: 'Speed up search', env: { redis_db: 3 } },
];

test('each Redis database says how many keys it holds and which tasks use it', () => {
    const places = Browse.redisPlaces(
        [
            { index: 0, keys: 1200 },
            { index: 3, keys: 1 },
            { index: 4, keys: 0 },
        ],
        Browse.redisOwners(agents),
    );
    expect(places).toEqual([
        { id: '0', label: 'Database 0', detail: '1,200 keys', empty: false },
        { id: '3', label: 'Database 3', detail: '1 key · Fix the checkout, Speed up search', empty: false },
        { id: '4', label: 'Database 4', detail: '0 keys', empty: true },
    ]);
});

test('a database a task uses is not dimmed, even before its app has stored anything', () => {
    const [place] = Browse.redisPlaces([{ index: 3, keys: 0 }], Browse.redisOwners(agents));
    expect(place.empty).toBe(false);
});

test('a key that lives for ever says nothing about expiring', () => {
    expect(Browse.ttlText(-1)).toBe('');
    expect(Browse.ttlText(-2)).toBe('Expired');
    expect(Browse.ttlText(42)).toBe('Expires in 42s');
    expect(Browse.ttlText(600)).toBe('Expires in 10 min');
    expect(Browse.ttlText(7200)).toBe('Expires in 2 h');
    expect(Browse.ttlText(3 * 86_400)).toBe('Expires in 3 d');
});

test('a value says its kind, size and expiry, and when only part of it is shown', () => {
    expect(Browse.valueSummary({ kind: 'string', ttl: 600, length: 3, text: 'abc', rows: [], cut: false })).toBe('String · 3 bytes · Expires in 10 min');
    expect(Browse.valueSummary({ kind: 'string', ttl: -1, length: 100_000, text: 'é'.repeat(10), rows: [], cut: true })).toBe('String · 100,000 bytes · First 20 bytes shown');
    expect(Browse.valueSummary({ kind: 'list', ttl: -1, length: 1, text: null, rows: [['0', 'xx…']], cut: true })).toBe('List · 1 item · Long items shortened');
    const rows = Array.from({ length: 200 }, (_, index) => [String(index), 'job']);
    expect(Browse.valueSummary({ kind: 'list', ttl: -1, length: 5000, text: null, rows, cut: true })).toBe('List · 5,000 items · First 200 shown');
    expect(Browse.valueSummary({ kind: 'hash', ttl: -1, length: 1, text: null, rows: [['name', 'Ada']], cut: false })).toBe('Hash · 1 item');
});

test('each kind of value gets headings that say what its columns hold', () => {
    expect(Browse.valueColumns('hash')).toEqual(['Field', 'Value']);
    expect(Browse.valueColumns('zset')).toEqual(['Member', 'Score']);
    expect(Browse.valueColumns('string')).toEqual([]);
    expect(Browse.kindName('zset')).toBe('Sorted set');
    expect(Browse.kindName('ReJSON-RL')).toBe('ReJSON-RL');
});

test('a string holding JSON is laid out, and anything else is left as it is', () => {
    expect(Browse.prettyText('{"user":1,"roles":["admin"]}')).toBe('{\n  "user": 1,\n  "roles": [\n    "admin"\n  ]\n}');
    expect(Browse.prettyText('a:2:{i:0;s:1:"x";}')).toBe('a:2:{i:0;s:1:"x";}');
    expect(Browse.prettyText('{not json')).toBe('{not json');
});

test('a page of documents says which ones it shows and where the others start', () => {
    const page = (skip: number, shown: number, total: number) => ({ documents: Array.from({ length: shown }, () => '{}'), skip, total });
    expect(Browse.pageText(page(0, 0, 0))).toBe('No documents');
    expect(Browse.pageText(page(0, 3, 3))).toBe('3 documents');
    expect(Browse.pageText(page(0, 50, 120))).toBe('1–50 of 120');
    expect(Browse.pageText(page(100, 20, 120))).toBe('101–120 of 120');
    expect(Browse.pages(page(0, 50, 120), 50)).toEqual({ previous: null, next: 50 });
    expect(Browse.pages(page(100, 20, 120), 50)).toEqual({ previous: 50, next: null });
});

test('a page past the last document, as after some were deleted, goes back but not on to itself', () => {
    expect(Browse.pages({ documents: [], skip: 50, total: 120 }, 50)).toEqual({ previous: 0, next: null });
});

test('MongoDB databases show their size on disk', () => {
    expect(Browse.mongoPlaces([{ name: 'shop', size: 81_920 }])).toEqual([{ id: 'shop', label: 'shop', detail: '80.0 KB', empty: false }]);
});

test('a json value keeps its numbers as they were saved', () => {
    expect(Browse.prettyText('{"user":9007199254740993,"score":2.50}')).toBe('{\n  "user": 9007199254740993,\n  "score": 2.50\n}');
});
