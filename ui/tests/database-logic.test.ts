import { expect, test } from 'vitest';
import * as logic from '../database-logic.ts';
import type { DatabaseView } from '../rust/DatabaseView.ts';

const snapshot = { id: '1765890000000.sql', taken_at: '2026-12-16T10:00:00+01:00', size: 2048 };
const database = (name: string, size: number | null, snapshots = 0): DatabaseView => ({ name, size, snapshots: Array.from({ length: snapshots }, () => snapshot) });

test('sizes read as people say them', () => {
    expect([512, 49152, 3_355_443, 1_181_116_006].map(logic.sizeText)).toStrictEqual(['512 B', '48.0 KB', '3.2 MB', '1.1 GB']);
});

test('a database says its size and snapshots, and a deleted one that its snapshots are kept', () => {
    expect(logic.databaseDetail(database('shop', 49152))).toBe('48.0 KB');
    expect(logic.databaseDetail(database('shop', 49152, 2))).toBe('48.0 KB · 2 snapshots');
    expect(logic.databaseDetail(database('old', null, 1))).toBe('Deleted · 1 snapshot kept');
    expect(logic.databasesSummary([])).toBe('No databases yet. Create one for your app.');
    expect(logic.databasesSummary([database('shop', 1), database('old', null, 1)])).toBe('1 database');
});
