// The menu with the snapshots a project's new tasks can start with. `services/templates.rs`
// finds them and copies the one picked.

import { sizeText } from './database-logic.ts';
import type { StartSnapshot } from './rust/StartSnapshot.ts';
import type { StartSnapshots } from './rust/StartSnapshots.ts';

/** The menu value for starting with an empty database. */
export const EMPTY = '';

/** The menu value for a saved pick. */
export function menuValue(pick: StartSnapshot | null | undefined): string {
    // None of the three has a slash in it.
    return pick ? `${pick.service}/${pick.database}/${pick.snapshot}` : EMPTY;
}

/** The pick to save for a menu value. */
export function pickOf(value: string): StartSnapshot | null {
    const [service, database, snapshot] = value.split('/');
    return service && database && snapshot ? { service, database, snapshot } : null;
}

/**
 * What the menu offers; `when` says how long ago a snapshot was taken. A saved one that can't be
 * used now stays in the list, so saving the rest keeps it, and says why.
 */
export function menuOptions(offered: StartSnapshots | null, saved: StartSnapshot | null | undefined, when: (takenAt: string) => string): { value: string; label: string }[] {
    const options = (offered?.snapshots ?? []).map(({ pick, taken_at, size }) => ({ value: menuValue(pick), label: `${pick.database} · ${when(taken_at)} · ${sizeText(size)}` }));
    const own = menuValue(saved);
    if (saved && !options.some((option) => option.value === own)) options.unshift({ value: own, label: `${saved.database} · unavailable` });
    return [{ value: EMPTY, label: 'None' }, ...options];
}

/** The help under the setting. */
export function helpText(offered: StartSnapshots | null): string {
    if (!offered) return 'Needs a local MySQL or PostgreSQL database in <code>.env</code>.';
    return offered.snapshots.length ? 'Copied in before the setup script runs.' : 'Take a snapshot in Services first.';
}
