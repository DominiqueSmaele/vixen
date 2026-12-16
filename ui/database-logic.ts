// Pure helpers for the Databases drawer: no DOM, no Tauri, so they can be tested without a browser.
import type { DatabaseView } from './rust/DatabaseView.ts';

/** Bytes as people read them: 512 B, 48.0 KB, 3.2 MB, 1.1 GB. */
function sizeText(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    const units = ['KB', 'MB', 'GB', 'TB'];
    let value = bytes / 1024;
    let unit = 0;
    while (value >= 1024 && unit < units.length - 1) {
        value /= 1024;
        unit += 1;
    }
    return `${value.toFixed(1)} ${units[unit]}`;
}

/** What a database's row says under its name. */
function databaseDetail(database: DatabaseView): string {
    const snapshots = database.snapshots.length;
    const kept = snapshots === 1 ? '1 snapshot' : `${snapshots} snapshots`;
    if (database.size === null) return `Deleted · ${kept} kept`;
    return snapshots ? `${sizeText(database.size)} · ${kept}` : sizeText(database.size);
}

/** The drawer's subtitle, or what to do when there's nothing yet. */
function databasesSummary(databases: DatabaseView[]): string {
    const live = databases.filter((database) => database.size !== null).length;
    if (!databases.length) return 'No databases yet. Create one for your app.';
    return live === 1 ? '1 database' : `${live} databases`;
}

export { sizeText, databaseDetail, databasesSummary };
