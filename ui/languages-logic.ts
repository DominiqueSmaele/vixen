// Pure helpers for languages: the versions in the Services view and a project's picks. No DOM,
// no Tauri, so they can be tested without a browser.
import type { LanguageJob } from './rust/LanguageJob.ts';
import type { LanguageView } from './rust/LanguageView.ts';
import type { PhpSettings } from './rust/PhpSettings.ts';
import type { PhpView } from './rust/PhpView.ts';
import type { ProjectLanguage } from './rust/ProjectLanguage.ts';
import type { VersionView } from './rust/VersionView.ts';

/** The pick that leaves a language to the login shell. `languages/mod.rs` has the same. */
const AS_SHELL = 'shell';
/** The menu value without a pick: the project's own files decide. */
const FOLLOW = '';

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

/** How a language stands, under its name. */
function languageSummary(language: LanguageView): string {
    const count = language.versions.length;
    if (!count) return 'Not installed';
    const updates = language.versions.filter((version) => version.update).length;
    return `${count} ${count === 1 ? 'version' : 'versions'}${updates ? ` · ${updates} to update` : ''}`;
}

/** What an update button says. One that moves to another line says where to. */
function updateLabel(version: VersionView): string {
    return version.moves_to ? `Update to ${version.moves_to}` : 'Update';
}

/** What to ask before a version goes, or null when nothing runs on it. */
function inUseWarning(version: VersionView): string | null {
    return version.used_by.length ? `${listed(version.used_by)} ${version.used_by.length === 1 ? 'runs' : 'run'} on it.` : null;
}

/** The PHP settings that can be changed, with a value to show as an example. */
const PHP_LIMITS = [
    { key: 'memory_limit', label: 'Memory limit', help: 'For each script. -1 is no limit.', example: '512M' },
    { key: 'upload_max_filesize', label: 'Largest upload', help: 'For each file.', example: '64M' },
    { key: 'post_max_size', label: 'Largest request', help: 'Needs room for the uploads in it.', example: '64M' },
    { key: 'max_execution_time', label: 'Time limit', help: 'In seconds. PHP’s own web server and command line have none.', example: '60' },
];

/** What a PHP setting's empty field shows: PHP's own value, or else an example. */
function phpPlaceholder(view: PhpView, limit: (typeof PHP_LIMITS)[number]): string {
    const own = view.own[limit.key];
    return own ? `${own}, PHP’s own` : `Such as ${limit.example}`;
}

/** The PHP settings to save: what was typed, and Xdebug as it is unless its switch was used. */
function phpSettings(typed: Record<string, string>, xdebug: boolean | null, view: PhpView): PhpSettings {
    const limits = Object.fromEntries(
        Object.entries(typed)
            .map(([key, value]) => [key, value.trim()])
            .filter(([, value]) => value),
    );
    return { limits, xdebug: xdebug === xdebugOn(view) ? view.settings.xdebug : xdebug };
}

/** Xdebug's switch: null when there's no Xdebug to switch. */
function xdebugOn(view: PhpView): boolean | null {
    const xdebug = view.extensions.find((extension) => extension.id === 'xdebug');
    return !xdebug || xdebug.state === 'missing' ? null : view.settings.xdebug !== false;
}

/** What a project can run a language with: what it asks for, the login shell's, or a version. */
function pickOptions(language: ProjectLanguage): { value: string; label: string }[] {
    const versions = language.options.map(({ id, label }) => ({ value: id, label }));
    return [{ value: FOLLOW, label: 'As the project asks' }, { value: AS_SHELL, label: 'Your login shell’s' }, ...versions];
}

/** What a project runs a language with and why, under its name. */
function projectLanguageText(language: ProjectLanguage): string {
    const { asked, state, version, name } = language;
    const wants = asked ? `Asks for ${asked.text} in ${asked.file}` : '';
    const shell = 'Runs your login shell’s';
    const then = (runs: string) => (wants ? `${wants}. ${runs}.` : `${runs}.`);
    if (state === 'gone') return 'The version you picked isn’t installed, so nothing runs.';
    if (state === 'none_fits') return `${wants}, which isn’t installed. ${shell}.`;
    if (state === 'own') return then(`Runs ${language.pick ? 'your pick, ' : ''}${version ?? name}`);
    if (state === 'shell_fits') return then(`${shell} ${version ?? name}`);
    if (asked && !asked.understood && !language.pick) return `${wants}, which Vixen can’t read. ${shell}.`;
    return then(shell);
}

/** Whether something is missing that the user should see to. */
function isMissing(language: ProjectLanguage): boolean {
    return language.state === 'gone' || language.state === 'none_fits';
}

/** The picks to save, after the user picked `value` for `language`. */
function withPick(picks: Record<string, string | undefined>, language: string, value: string): Record<string, string> {
    const kept = Object.entries(picks).filter((entry): entry is [string, string] => entry[0] !== language && entry[1] !== undefined);
    return Object.fromEntries(value === FOLLOW ? kept : [...kept, [language, value]]);
}

export {
    AS_SHELL,
    dropsText,
    FOLLOW,
    inUseWarning,
    isBusy,
    isMissing,
    jobText,
    languageSummary,
    PHP_LIMITS,
    phpPlaceholder,
    phpSettings,
    pickOptions,
    projectLanguageText,
    updateLabel,
    versionNotes,
    versionsToShow,
    withPick,
    xdebugOn,
};
