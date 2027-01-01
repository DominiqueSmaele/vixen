// Languages: the versions on this Mac in the Services view, which Homebrew installs, updates and
// removes, and the version each project runs with, in its settings. Uses call, listen, need,
// showDialog and toast from app.ts.
import type { LanguagesView } from './rust/LanguagesView.ts';
import type { LanguageView } from './rust/LanguageView.ts';
import type { ProjectLanguage } from './rust/ProjectLanguage.ts';
import type { VersionView } from './rust/VersionView.ts';
import { $, call, closest, copyText, escapeHtml, listen, need, showDialog, toast } from './app.ts';
import { ContextMenu } from './context-menu.ts';
import * as Logic from './languages-logic.ts';
import { selectMenuHtml } from './select-menu.ts';

const languagesState: {
    view: LanguagesView | null;
    /** The languages whose every version is listed. */
    open: Set<string>;
    /** Homebrew is being asked for its list. */
    checking: boolean;
} = { view: null, open: new Set(), checking: false };

const MORE = '<svg viewBox="0 0 24 24"><path d="M5 12h.01M12 12h.01M19 12h.01" stroke-width="2.6"/></svg>';

const languageColors: Record<string, string> = {
    php: 'linear-gradient(135deg, #8d92c9, #4f5b93)',
    node: 'linear-gradient(135deg, #6cc24a, #3c873a)',
    python: 'linear-gradient(135deg, #4b8bbe, #306998)',
    ruby: 'linear-gradient(135deg, #e0443e, #9b111e)',
    go: 'linear-gradient(135deg, #35c5e0, #007d9c)',
};

/** What to call after the versions on this Mac changed, while a project's settings are open. */
let projectSettingsShown: (() => void) | null = null;

// ---- Services view ------------------------------------------------------------

function renderLanguages(): void {
    const { view, checking } = languagesState;
    if (!view) return;
    need('#languages').innerHTML = `
        <section class="service-group">
            <header>
                <h2>Languages</h2>
                <span>${view.homebrew ? 'Each project runs on the version it asks for' : 'Homebrew installs them. Get it from brew.sh'}</span>
                <button type="button" class="link-button" id="languages-check" ${checking || !view.homebrew ? 'disabled' : ''}>${checking ? 'Checking…' : 'Check for Updates'}</button>
            </header>
            <div class="service-list">${view.languages.map((language) => languageRow(language, view)).join('')}</div>
        </section>`;
}

function languageRow(language: LanguageView, view: LanguagesView): string {
    const id = escapeHtml(language.id);
    const { shown, hidden } = Logic.versionsToShow(language, languagesState.open.has(language.id));
    const installing = language.available.filter((version) => version.job);
    const nothing = !shown.length && !installing.length;
    return `
        <article class="service-row language-row" data-language="${id}">
            <div class="service-icon language-icon" style="background:${languageColors[language.id] ?? 'var(--surface-3)'}" aria-hidden="true">${escapeHtml(language.name.slice(0, 2))}</div>
            <div class="service-info">
                <div class="service-name">${escapeHtml(language.name)}</div>
                ${nothing ? `<div class="service-detail">${hidden ? 'None from Homebrew' : 'Not installed'}</div>` : ''}
            </div>
            <div class="service-actions">
                <button type="button" class="button" data-language-add="${id}" aria-haspopup="menu" ${view.listed && language.available.length ? '' : 'disabled'}>Add Version</button>
            </div>
            ${
                shown.length || hidden || installing.length
                    ? `<div class="language-versions">
                ${shown.map((version) => versionRow(language, version)).join('')}
                ${installing.map((version) => jobRow(language, version)).join('')}
                ${hidden || languagesState.open.has(language.id) ? `<button type="button" class="link-button" data-language-open="${id}">${hidden ? `Show ${hidden} from other tools` : 'Show fewer'}</button>` : ''}
            </div>`
                    : ''
            }
        </article>`;
}

/** A version on this Mac. Only Homebrew's has buttons: Vixen leaves the rest alone. */
function versionRow(language: LanguageView, version: VersionView): string {
    const keys = `data-language="${escapeHtml(language.id)}" data-version="${escapeHtml(version.id)}"`;
    const busy = Logic.isBusy(version.job);
    const notes = busy ? [Logic.jobText(version.job)] : [...Logic.versionNotes(version), version.path];
    return `
        <div class="language-version" ${keys}>
            <span class="version">${escapeHtml(version.version)}</span>
            <span class="language-source" title="${escapeHtml(version.path)}">${escapeHtml(version.source)}</span>
            <span class="language-note" title="${escapeHtml(notes.join(' · '))}">${escapeHtml(notes.join(' · '))}</span>
            ${busy ? '<span class="spinner"></span>' : ''}
            ${version.update && !busy ? `<button type="button" class="button" data-language-update title="To ${escapeHtml(version.update)}">${escapeHtml(Logic.updateLabel(version))}</button>` : ''}
            <button type="button" class="icon-button" data-language-menu aria-haspopup="menu" title="More" ${busy ? 'disabled' : ''}>${MORE}</button>
            ${failureHtml(version.job)}
        </div>`;
}

/** A version that's being installed, or that failed to. */
function jobRow(language: LanguageView, version: LanguageView['available'][number]): string {
    const busy = Logic.isBusy(version.job);
    return `
        <div class="language-version" data-language="${escapeHtml(language.id)}" data-line="${escapeHtml(version.line)}">
            <span class="version">${escapeHtml(version.version)}</span>
            <span class="language-source">Homebrew</span>
            <span class="language-note">${escapeHtml(busy ? Logic.jobText(version.job) : 'Not installed')}</span>
            ${busy ? '<span class="spinner"></span>' : '<button type="button" class="button" data-language-retry>Try Again</button>'}
            ${failureHtml(version.job)}
        </div>`;
}

function failureHtml(job: VersionView['job']): string {
    return job?.state === 'failed' ? `<div class="service-error">${escapeHtml(job.message)}</div>` : '';
}

let loading = false;
let loadAgain = false;

/** Read the versions afresh. Changes come in bursts while Homebrew works: one look at a time. */
async function loadLanguages(): Promise<void> {
    if (loading) {
        loadAgain = true;
        return;
    }
    loading = true;
    try {
        languagesState.view = await call<LanguagesView>('list_languages');
        renderLanguages();
    } finally {
        loading = false;
    }
    if (loadAgain) {
        loadAgain = false;
        await loadLanguages();
    }
}

/** Ask Homebrew which versions it has; with `update`, whether there are newer ones. */
async function checkHomebrew(update: boolean): Promise<void> {
    if (languagesState.checking) return;
    languagesState.checking = true;
    renderLanguages();
    try {
        await call('refresh_languages', { update });
    } finally {
        languagesState.checking = false;
        await loadLanguages();
    }
    if (update) toast('Homebrew’s versions are up to date here.');
}

async function openLanguages(): Promise<void> {
    await loadLanguages();
    if (languagesState.view?.homebrew && !languagesState.view.listed) await checkHomebrew(false);
}

function languageOf(id: string | undefined): LanguageView | undefined {
    return languagesState.view?.languages.find((language) => language.id === id);
}

async function installLanguage(language: string, line: string): Promise<void> {
    await call('install_language', { language, line });
}

function showAddMenu(button: HTMLElement, language: LanguageView): void {
    const entries = language.available.map((version) => ({
        label: `${language.name} ${version.line}`,
        help: version.drops_on ? `${version.version}, ${Logic.dropsText(version.drops_on)}` : version.version,
        disabled: Logic.isBusy(version.job),
        run: () => installLanguage(language.id, version.line),
    }));
    ContextMenu.openUnder(button.getBoundingClientRect(), entries);
}

/** Ask first when a project or the login shell runs on a version that goes away. */
async function updateVersion(language: LanguageView, version: VersionView): Promise<void> {
    const warning = version.moves_to ? Logic.inUseWarning(version) : null;
    if (warning) {
        const sure = await showDialog({
            title: `Update ${language.name} ${version.version} to ${version.moves_to}?`,
            body: `${escapeHtml(warning)} Homebrew keeps only the new one.`,
            actions: [
                { label: 'Cancel', value: null },
                { label: 'Update', value: 'update', className: 'button-primary' },
            ],
        });
        if (!sure) return;
    }
    await call('update_language', { language: language.id, id: version.id, evenInUse: warning !== null });
}

async function removeVersion(language: LanguageView, version: VersionView): Promise<void> {
    const warning = Logic.inUseWarning(version);
    const sure = await showDialog({
        title: `Remove ${language.name} ${version.version}?`,
        body: warning ? `${escapeHtml(warning)} Projects that picked it stop until you pick another.` : 'Homebrew uninstalls it from this Mac.',
        actions: [
            { label: 'Cancel', value: null },
            { label: warning ? 'Remove Anyway' : 'Remove', value: 'remove', className: 'button-danger' },
        ],
    });
    if (!sure) return;
    await call('remove_language', { language: language.id, id: version.id, evenInUse: warning !== null });
}

function showVersionMenu(button: HTMLElement, language: LanguageView, version: VersionView): void {
    ContextMenu.openUnder(button.getBoundingClientRect(), [
        { label: Logic.updateLabel(version), hidden: !version.update, run: () => updateVersion(language, version) },
        { label: 'Copy Path', run: () => copyText(version.path) },
        { label: 'Remove…', danger: true, hidden: !version.managed, run: () => removeVersion(language, version) },
    ]);
}

// ---- Project settings -----------------------------------------------------------

/**
 * The language menus in a project's settings, drawn in `element`: what the project asks for, what
 * runs and what to install. `picks` gives those to save; `close` is for when the dialog goes.
 */
function editProjectLanguages(element: HTMLElement, projectId: string, saved: Record<string, string | undefined>): { picks: () => Record<string, string>; close: () => void } {
    let picks = Logic.withPick(saved, '', Logic.FOLLOW);
    let asked = 0;
    const load = async () => {
        // Only the latest answer counts: picks change faster than they're looked up.
        const turn = ++asked;
        const languages = await call<ProjectLanguage[]>('project_languages', { projectId, picks });
        if (turn === asked && element.isConnected) element.innerHTML = languages.map(projectLanguageHtml).join('');
    };
    const reload = () => void load().catch(() => {});
    element.innerHTML = '<span class="field-help">Looking at the project…</span>';
    element.onchange = (event) => {
        const input = closest<HTMLInputElement>(event, '[data-project-language]')?.querySelector<HTMLInputElement>('input[type="hidden"]');
        const language = closest(event, '[data-project-language]')?.dataset.projectLanguage;
        if (!input || !language) return;
        picks = Logic.withPick(picks, language, input.value);
        reload();
    };
    element.onclick = (event) => {
        const button = closest<HTMLButtonElement>(event, '[data-project-install]');
        const language = closest(event, '[data-project-language]')?.dataset.projectLanguage;
        if (!button || !language) return;
        button.disabled = true;
        button.textContent = 'Installing…';
        // Homebrew's steps tell this page to look again, which shows how it ended.
        installLanguage(language, button.dataset.projectInstall ?? '')
            .catch(() => {})
            .finally(reload);
    };
    projectSettingsShown = () => {
        if (!element.querySelector('[data-project-install]:disabled')) reload();
    };
    reload();
    return { picks: () => picks, close: () => (projectSettingsShown = null) };
}

function projectLanguageHtml(language: ProjectLanguage): string {
    const missing = Logic.isMissing(language);
    return `
        <div class="project-language" data-project-language="${escapeHtml(language.id)}">
            <div class="field-inline">
                <span class="field-text"><span class="field-label">${escapeHtml(language.name)}</span><span class="field-help ${missing ? 'warning' : ''}">${escapeHtml(Logic.projectLanguageText(language))}</span></span>
                ${selectMenuHtml({ id: `ps-language-${language.id}`, name: language.name, value: language.pick ?? Logic.FOLLOW, options: Logic.pickOptions(language) })}
            </div>
            ${
                language.install
                    ? `<button type="button" class="button" data-project-install="${escapeHtml(language.install)}">Install ${escapeHtml(language.name)} ${escapeHtml(language.install)}</button>`
                    : missing
                      ? '<span class="field-help">Homebrew doesn’t have it. Pick another version.</span>'
                      : ''
            }
        </div>`;
}

// ---- Events -----------------------------------------------------------------------

async function initLanguages(): Promise<void> {
    const section = need('#languages');
    section.addEventListener('click', (event) => {
        const target = closest<HTMLButtonElement>(event, 'button');
        if (!target) return;
        if (target.id === 'languages-check') void checkHomebrew(true).catch(() => {});
        const { languageAdd, languageOpen } = target.dataset;
        if (languageOpen) {
            if (!languagesState.open.delete(languageOpen)) languagesState.open.add(languageOpen);
            renderLanguages();
        }
        const adding = languageOf(languageAdd);
        if (adding) showAddMenu(target, adding);

        const row = closest(event, '.language-version');
        const language = languageOf(row?.dataset.language);
        if (!row || !language) return;
        if ('languageRetry' in target.dataset) void installLanguage(language.id, row.dataset.line ?? '').catch(() => {});
        const version = language.versions.find((candidate) => candidate.id === row.dataset.version);
        if (!version) return;
        if ('languageUpdate' in target.dataset) void updateVersion(language, version).catch(() => {});
        if ('languageMenu' in target.dataset) showVersionMenu(target, language, version);
    });
    window.addEventListener('vixen:view-changed', (event) => {
        if (event instanceof CustomEvent && event.detail === 'services') void openLanguages().catch(() => {});
    });
    await listen('languages-changed', () => {
        if ($('#view-services.active')) void loadLanguages().catch(() => {});
        projectSettingsShown?.();
    });
}

export { editProjectLanguages, initLanguages };
