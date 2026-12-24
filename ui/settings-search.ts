// The search field above Settings' sections, its results, and the way from a result to its row.
// What can be found is read from the rows settings.ts draws, each time it's needed: there is no
// second list of settings to keep. Uses app.ts's helpers and settings.ts's sections.
//
// The rules it keeps:
// - Only labels, help and choices are read. A value is never searched or shown: not a field's,
//   nor what help shows as one (`.mono`, or marked `data-unsearched`).
// - Searching changes no setting, and hides the open section rather than drawing it again, so
//   what's typed in it stays.
// - A result leads to a row by its id, looked up in the page as it's drawn by then.

import { $, closest, escapeHtml, need, pageCovered } from './app.ts';
import { type Item, Palette } from './palette-logic.ts';
import { bySection, findSettings, type FoundSetting, foundText, highlighted, markedPieces, type SettingRow } from './settings-search-logic.ts';
import * as Settings from './settings-logic.ts';
import { showRowOf, wholeSectionHtml } from './settings.ts';
import { shortcutTitle } from './shortcuts.ts';

const searchState = {
    query: '',
    found: [] as FoundSetting[],
    /** The id of the highlighted result, which stays highlighted when Settings is drawn again. */
    active: '',
    /** How far the section was scrolled before the results took its place. */
    scrolled: 0,
    /** The row a result led to: kept in view and lit until `until`, however often it's drawn again, up to the user's next move. */
    target: null as { id: string; until: number } | null,
};

/** How long the row a result leads to stays lit. */
const LIT_MS = 2000;
/** The settings ⌘K offers at most, so they don't crowd out tasks. */
const MOST_IN_PALETTE = 4;
/** What Settings draws for a setting. Storage's rows for tasks are no settings. */
const ROWS = '.settings-row:not(.storage-row), .provider-head, .settings-section-head';
/** What can be picked, pressed or filled in, in a row. Save, Remove and the like say nothing about which setting it is. */
const CHOICES = '.segmented button, [role="option"], .stack-chip, label, .button:not([type="submit"], .button-ghost)';
/** What a row shows of the user's own: paths, keys, addresses and prompts. */
const VALUES = '.mono, [data-unsearched]';

// ---- Reading the rows -----------------------------------------------------------------

const tidy = (text: string) => text.replaceAll(/\s+/g, ' ').trim();

/** An element's text without the values in it. */
function ownText(element: Element | null): string {
    const copy = element?.cloneNode(true);
    if (!(copy instanceof Element)) return '';
    copy.querySelectorAll(VALUES).forEach((value) => value.remove());
    return tidy(copy.textContent ?? '');
}

/** The help of a row, or nothing when it shows a value: a sentence with a hole helps nobody. */
function helpOf(row: Element): string {
    const help = row.querySelector('.settings-text .settings-help, .provider-title .settings-help, .tunnel-form-help');
    return !help || help.matches(VALUES) || help.querySelector(VALUES) ? '' : tidy(help.textContent ?? '');
}

const labelOf = (row: HTMLElement) => row.dataset.label ?? ownText(row.querySelector('.settings-label'));

/** The provider whose open card a row is in; empty for the card's own head and every other row. */
const providerOf = (row: Element) => row.closest('.provider-body')?.closest<HTMLElement>('[data-provider]')?.dataset.provider ?? '';

const idOf = (section: string, row: HTMLElement) => JSON.stringify([section, providerOf(row), row.dataset.row ?? labelOf(row)]);

/** The rows of one section, from its HTML with every menu and card open. */
function readRows({ id: section, label: sectionLabel }: { id: string; label: string }): SettingRow[] {
    // Nothing in a template runs, loads or shows.
    const template = document.createElement('template');
    template.innerHTML = wholeSectionHtml(section);
    return [...template.content.querySelectorAll<HTMLElement>(ROWS)].flatMap((row) => {
        const label = labelOf(row);
        if (!label) return [];
        const card = row.closest('.provider-body')?.closest('.provider-card') ?? null;
        return [
            {
                id: idOf(section, row),
                section,
                sectionLabel,
                provider: providerOf(row),
                group: card ? ownText(card.querySelector('.provider-title .settings-label')) : ownText(row.closest('.settings-section')?.querySelector('h2') ?? null),
                label,
                help: helpOf(row),
                choices: [...new Set([...row.querySelectorAll(CHOICES)].map(ownText).filter(Boolean))],
                words: row.dataset.words ?? '',
            },
        ];
    });
}

/** Every setting there is now. Read again for each search, so it can't fall behind the page. */
function settingRows(): SettingRow[] {
    return Settings.sections.flatMap(readRows);
}

// ---- The field and its results --------------------------------------------------------

/** The field, drawn once: Settings draws the rest again around it. */
function searchFieldHtml(): string {
    return `
        <div class="settings-search" role="search">
            <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>
            <input type="search" id="settings-search" role="combobox" aria-label="Search settings" aria-autocomplete="list" aria-expanded="false" aria-controls="settings-results"
                placeholder="Search" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" ${shortcutTitle('Search settings', 'find-task')}>
        </div>`;
}

const markedHtml = (text: string) =>
    markedPieces(text, searchState.query)
        .map((piece) => (piece.hit ? `<mark>${escapeHtml(piece.text)}</mark>` : escapeHtml(piece.text)))
        .join('');

function resultHtml({ row, detail }: FoundSetting, index: number, active: boolean): string {
    const place = row.group === row.sectionLabel ? '' : row.group;
    return `
        <div class="settings-result ${active ? 'active' : ''}" role="option" id="settings-result-${index}" aria-selected="${active}" data-setting-result="${index}">
            <div class="settings-result-label">${markedHtml(row.label)}</div>
            ${place ? `<div class="settings-result-place">${markedHtml(place)}</div>` : ''}
            ${detail ? `<div class="settings-help">${markedHtml(detail)}</div>` : ''}
        </div>`;
}

/** Whether results are in the open section's place. */
const searching = () => searchState.query.trim() !== '';

/** Show what matches now in place of the open section, or the section again without a search. */
function drawResults(): void {
    const results = $('#settings-results');
    const content = $('#settings-content');
    if (!results || !content) return;
    const open = searching();
    const page = need('#view-settings .page-body');
    if (open && results.hidden) searchState.scrolled = page.scrollTop;
    const closing = !open && !results.hidden;
    content.hidden = open;
    results.hidden = !open;

    const groups = open ? bySection(findSettings(settingRows(), searchState.query)) : [];
    const found = groups.flatMap((group) => group.found);
    const active = highlighted(found, searchState.active);
    searchState.found = found;
    searchState.active = found[active]?.row.id ?? '';
    let index = 0;
    results.innerHTML = groups
        .map(
            (group) => `
                <div class="settings-section" role="group" aria-labelledby="settings-results-${group.section}">
                    <h2 id="settings-results-${group.section}">${markedHtml(group.label)}</h2>
                    <div class="settings-card">${group.found.map((setting) => resultHtml(setting, index, index++ === active)).join('')}</div>
                </div>`,
        )
        .join('');

    const status = need('#settings-search-status');
    // Heard after each search, and seen when there is nothing else to see.
    status.textContent = open ? foundText(found.length, searchState.query) : '';
    status.classList.toggle('only-heard', found.length > 0);
    const field = need('#settings-search');
    field.setAttribute('aria-expanded', String(found.length > 0));
    if (found.length) field.setAttribute('aria-activedescendant', `settings-result-${active}`);
    else field.removeAttribute('aria-activedescendant');
    if (closing) page.scrollTop = searchState.scrolled;
}

function setQuery(query: string): void {
    searchState.query = query;
    searchState.active = '';
    const field = $<HTMLInputElement>('#settings-search');
    if (field && field.value !== query) field.value = query;
    drawResults();
    if (searching()) need('#view-settings .page-body').scrollTop = 0;
}

/** End the search, for a section that is opened. */
function closeSettingsSearch(): void {
    searchState.target = null;
    if (searchState.query) setQuery('');
}

/** Highlight the result at `index`. */
function highlight(index: number): void {
    const found = searchState.found[index];
    if (!found || found.row.id === searchState.active) return;
    searchState.active = found.row.id;
    document.querySelectorAll('#settings-results .settings-result').forEach((result, at) => {
        result.classList.toggle('active', at === index);
        result.setAttribute('aria-selected', String(at === index));
    });
    need('#settings-search').setAttribute('aria-activedescendant', `settings-result-${index}`);
}

/** Give the field the keyboard, with what was searched for selected. */
function focusSettingsSearch(): void {
    if (!pageCovered()) $<HTMLInputElement>('#settings-search')?.select();
}

// ---- To the row -----------------------------------------------------------------------

/** Open a found setting's section, and show its row. When it's gone by now, its section is open all the same. */
function openSetting(row: SettingRow): void {
    closeSettingsSearch();
    showRowOf(row.section, row.provider);
    searchState.target = { id: row.id, until: Date.now() + LIT_MS };
    showTarget(true);
    setTimeout(() => {
        if (searchState.target && searchState.target.until > Date.now()) return;
        document.querySelectorAll('#settings-content .lit').forEach((lit) => lit.classList.remove('lit'));
    }, LIT_MS);
}

/** Bring the row a result led to into view and light it up; with `focus`, give it the keyboard too, so Tab goes on to its control. */
function showTarget(focus = false): void {
    const { target } = searchState;
    if (!target || searching()) return;
    const [section] = JSON.parse(target.id) as [string];
    const row = [...document.querySelectorAll<HTMLElement>('#settings-content :is(' + ROWS + ')')].find((candidate) => idOf(section, candidate) === target.id);
    if (!row) return;
    row.scrollIntoView({ block: 'center' });
    row.classList.toggle('lit', Date.now() < target.until);
    // Drawn again, the row lost the keyboard it was given.
    if (!focus && document.activeElement !== document.body) return;
    row.tabIndex = -1;
    row.setAttribute('role', 'group');
    row.setAttribute('aria-label', labelOf(row));
    row.focus({ preventScroll: true });
}

/** Settings was drawn again, or what it would draw changed: show the results, or the row one led to, as they are now. */
function settingsRedrawn(): void {
    if (searching()) drawResults();
    else showTarget();
}

// ---- In ⌘K ----------------------------------------------------------------------------

/** The settings that match best, for ⌘K. */
function paletteSettings(query: string): Item[] {
    if (!query.trim()) return [];
    return findSettings(settingRows(), query)
        .slice(0, MOST_IN_PALETTE)
        .map(({ row }) => ({
            key: `setting:${row.id}`,
            group: 'Settings',
            label: row.label,
            hint: row.group === row.sectionLabel ? row.sectionLabel : `${row.sectionLabel} · ${row.group}`,
            shortcut: '',
            target: { kind: 'setting', row },
        }));
}

// ---- Events ---------------------------------------------------------------------------

function onKey(event: KeyboardEvent): void {
    if (event.isComposing || !searchState.query) return;
    if (event.key === 'Escape') {
        // Only the search ends; the next Escape does what it does without one.
        event.preventDefault();
        event.stopPropagation();
        setQuery('');
        $('#settings-search')?.focus();
        return;
    }
    const inField = event.target instanceof Element && event.target.id === 'settings-search';
    if (!inField || event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        event.preventDefault();
        const index = Palette.move(highlighted(searchState.found, searchState.active), event.key === 'ArrowDown' ? 1 : -1, searchState.found.length);
        highlight(index);
        $(`#settings-result-${index}`)?.scrollIntoView({ block: 'nearest' });
    } else if (event.key === 'Enter') {
        // Prevented, so it doesn't press what gets the keyboard next.
        event.preventDefault();
        const found = searchState.found[highlighted(searchState.found, searchState.active)];
        if (found) openSetting(found.row);
    }
}

function bindSettingsSearch(): void {
    const root = need('#settings');
    const resultAt = (event: Event) => Number(closest(event, '[data-setting-result]')?.dataset.settingResult ?? -1);
    // From the user's next move on, the page is theirs: drawing it again no longer scrolls to the row.
    for (const move of ['wheel', 'pointerdown', 'keydown']) {
        need('#view-settings').addEventListener(move, () => (searchState.target = null), { capture: true, passive: true });
    }
    root.addEventListener('input', (event) => {
        if (event.target instanceof HTMLInputElement && event.target.id === 'settings-search') setQuery(event.target.value);
    });
    root.addEventListener('keydown', onKey);
    root.addEventListener('mousemove', (event) => highlight(resultAt(event)));
    root.addEventListener('mousedown', (event) => {
        // The field keeps the keyboard.
        if (closest(event, '#settings-results')) event.preventDefault();
    });
    root.addEventListener('click', (event) => {
        const found = searchState.found[resultAt(event)];
        if (found) openSetting(found.row);
    });
}

export { bindSettingsSearch, closeSettingsSearch, focusSettingsSearch, openSetting, paletteSettings, searchFieldHtml, settingsRedrawn };
