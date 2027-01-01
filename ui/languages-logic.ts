// Pure helpers for the languages in the Services view. No DOM, no Tauri, so they can be tested
// without a browser.
import type { LanguageJob } from './rust/LanguageJob.ts';
import type { LanguageView } from './rust/LanguageView.ts';
import type { VersionView } from './rust/VersionView.ts';

/** `Shop`, `Shop and Blog`, or `Shop, Blog and Docs`. */
function listed(names: string[]): string {
    return names.length < 2 ? (names[0] ?? '') : `${names.slice(0, -1).join(', ')} and ${names.at(-1)}`;
}

/** `2027-12-31` as `31 December 2027`. */
function dayText(day: string): string {
    const date = new Date(`${day}T12:00:00`);
    return Number.isNaN(date.getTime()) ? day : date.toLocaleDateString('en-GB', { day: 'numeric', month: 'long', year: 'numeric' });
}

/** Until when Homebrew has a version. */
function dropsText(day: string): string {
    return `in Homebrew until ${dayText(day)}`;
}

/** Whether Homebrew is at work on a version, or about to be. */
function isBusy(job: LanguageJob | null): boolean {
    return job !== null && job.state !== 'failed';
}

/** What Homebrew is doing with a version, with its latest step. */
function jobText(job: LanguageJob | null): string {
    if (!job || job.state === 'failed') return '';
    if (job.state === 'waiting') return 'Waiting for Homebrew…';
    const doing = { installing: 'Installing…', updating: 'Updating…', removing: 'Removing…' }[job.state];
    return job.message ? `${doing} ${job.message}` : doing;
}

/** What there is to say of a version: what runs on it, and whether Homebrew still has it. */
function versionNotes(version: VersionView): string[] {
    const notes = [];
    if (version.used_by.length) notes.push(`Used by ${listed(version.used_by.map((name) => (name === 'Your login shell' ? 'your login shell' : name)))}`);
    if (version.dropped) notes.push('No longer in Homebrew, so it gets no updates');
    else if (version.drops_on) notes.push(`I${dropsText(version.drops_on).slice(1)}`);
    return notes;
}

/** A language's versions to list: Vixen's own and those in use, and the rest once `open`. */
function versionsToShow(language: LanguageView, open: boolean): { shown: VersionView[]; hidden: number } {
    const shown = open ? language.versions : language.versions.filter((version) => version.managed || version.used_by.length > 0);
    return { shown, hidden: language.versions.length - shown.length };
}

/** What an update button says. One that moves to another line says where to. */
function updateLabel(version: VersionView): string {
    return version.moves_to ? `Update to ${version.moves_to}` : 'Update';
}

/** What to ask before a version goes, or null when nothing runs on it. */
function inUseWarning(version: VersionView): string | null {
    return version.used_by.length ? `${listed(version.used_by)} ${version.used_by.length === 1 ? 'runs' : 'run'} on it.` : null;
}

export { dropsText, inUseWarning, isBusy, jobText, updateLabel, versionNotes, versionsToShow };
