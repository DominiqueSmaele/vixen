import { expect, test } from 'vitest';
import { runningSetup } from '../agents-logic.ts';
import type { Entry } from '../rust/Entry.ts';
import * as StartSnapshot from '../start-snapshot-logic.ts';
import { tool } from './fixtures.ts';

const pick = { service: 'postgres', database: 'shop', snapshot: '1765880000000.dump' };
const offered = { service: 'PostgreSQL', snapshots: [{ pick, taken_at: '2025-12-16T10:13:20+00:00', size: 1_288_490_189 }] };
const when = () => '16 Dec';

test('a project can start its tasks empty or with a snapshot, and its pick is saved as it was offered', () => {
    const options = StartSnapshot.menuOptions(offered, null, when);
    expect(options.map(({ label }) => label)).toEqual(['None', 'shop · 16 Dec · 1.2 GB']);
    expect(options.map(({ value }) => StartSnapshot.pickOf(value))).toEqual([null, pick]);
    expect(StartSnapshot.menuValue(null)).toBe(StartSnapshot.EMPTY);
});

test('a picked snapshot that is gone, or on another service, stays in the menu and says so', () => {
    const gone = { ...pick, service: 'mysql', database: 'old' };
    const options = StartSnapshot.menuOptions(offered, gone, when);
    expect(options.map(({ label }) => label)).toEqual(['None', 'old · unavailable', 'shop · 16 Dec · 1.2 GB']);
    expect(StartSnapshot.pickOf(StartSnapshot.menuValue(gone))).toEqual(gone);
    expect(StartSnapshot.menuOptions(null, pick, when)).toHaveLength(2);
    expect(StartSnapshot.menuOptions(offered, pick, when), 'not twice').toHaveLength(2);
});

test('the help says what is missing', () => {
    expect(StartSnapshot.helpText(null)).toContain('.env');
    expect(StartSnapshot.helpText({ ...offered, snapshots: [] })).toBe('Take a snapshot in Services first.');
    expect(StartSnapshot.helpText(offered)).toContain('before the setup script');
});

test('a task being set up says which step runs and how far it is', () => {
    const step = (output: string | null) => ({ ...tool('Setup'), summary: 'Database from the snapshot of shop · copying it', output }) as Entry;
    expect(runningSetup([step(null)])).toBe('Database from the snapshot of shop · copying it');
    expect(runningSetup([step('Done.')])).toBeNull();
    expect(runningSetup([])).toBeNull();
});
