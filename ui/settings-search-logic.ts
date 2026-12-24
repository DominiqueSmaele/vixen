// Finding a setting by any word of it: which rows match, in which order, and which parts of
// their text to mark. No DOM here; settings-search.ts reads the rows from what Settings draws.

/** A row of the Settings page, as the search knows it. It never holds what the user typed or saved in it. */
export type SettingRow = {
    /** The same for a row each time it's drawn, also when its label changes. */
    id: string;
    section: string;
    sectionLabel: string;
    /** The provider whose card has to be open for the row to show; empty for any other row. */
    provider: string;
    /** The heading the row is under. */
    group: string;
    label: string;
    help: string;
    /** What can be picked or pressed in it, such as Squash or Check Now. */
    choices: string[];
    /** Other words people use for it, such as "dark mode" for Appearance. */
    words: string;
};

/** A part of a text, and whether it's one of the words searched for. */
export type Piece = { text: string; hit: boolean };

/** A row that matches, with the line under its label that says why. */
export type FoundSetting = { row: SettingRow; detail: string };

/** The matching rows of one section. */
export type FoundSection = { section: string; label: string; found: FoundSetting[] };

/** What a typed word is worth by where it's found: the label first, then what else says what the row is. */
const WORTH = { label: 40, choice: 20, words: 18, help: 10, group: 6, section: 4 };
/** What a word in the middle of another is worth beside one at its start. */
const INSIDE = 0.6;
/** Added when the label has every typed word, so it comes before any other match. */
const ALL_IN_LABEL = 1000;
/** Added when the label is what was typed. */
const EXACT = 500;
/** Shorter words only match the start of a word: "ai" isn't meant to find "wait". */
const LEAST_INSIDE = 3;
/** The matching choices a result names at most. */
const MOST_CHOICES = 3;

/** `text` without case, accents and curly quotes, and for each of its characters where in `text` it comes from. */
function fold(text: string): { plain: string; from: number[] } {
    let plain = '';
    const from: number[] = [];
    let at = 0;
    for (const character of text) {
        const folded = character.toLowerCase().normalize('NFD').replaceAll(/\p{M}/gu, '').replaceAll(/[‘’]/g, "'").replaceAll(/[“”]/g, '"');
        plain += folded;
        for (let unit = 0; unit < folded.length; unit++) from.push(at);
        at += character.length;
    }
    return { plain, from };
}

/** The words typed, ready to compare. */
function wordsOf(query: string): string[] {
    return [...new Set(fold(query).plain.split(/\s+/).filter(Boolean))];
}

/** Where `word` is in `plain`: each place it starts, and whether a word starts there too. */
function placesOf(plain: string, word: string): { at: number; start: boolean }[] {
    const places: { at: number; start: boolean }[] = [];
    for (let at = plain.indexOf(word); at >= 0; at = plain.indexOf(word, at + word.length)) {
        const start = at === 0 || !/[\p{L}\p{N}]/u.test(plain[at - 1]);
        if (start || word.length >= LEAST_INSIDE) places.push({ at, start });
    }
    return places;
}

/** How well `text` has `word`, from 0 for not at all to 1 for at the start of a word. */
function fit(text: string, word: string): number {
    const places = placesOf(fold(text).plain, word);
    if (!places.length) return 0;
    return places.some((place) => place.start) ? 1 : INSIDE;
}

/** How well a row matches the typed words; 0 when one of them is nowhere in it. */
function score(row: SettingRow, words: string[]): number {
    let total = 0;
    let inLabel = 0;
    for (const word of words) {
        const label = fit(row.label, word);
        const worth = Math.max(
            label * WORTH.label,
            Math.max(0, ...row.choices.map((choice) => fit(choice, word))) * WORTH.choice,
            fit(row.words, word) * WORTH.words,
            fit(row.help, word) * WORTH.help,
            fit(row.group, word) * WORTH.group,
            fit(row.sectionLabel, word) * WORTH.section,
        );
        if (!worth) return 0;
        if (label) inLabel++;
        total += worth;
    }
    if (inLabel < words.length) return total;
    return total + ALL_IN_LABEL + (fold(row.label).plain === words.join(' ') ? EXACT : 0);
}

/** The line under a result's label: the choices that match when only they explain it, or else its help. */
function detailOf(row: SettingRow, words: string[]): string {
    const unexplained = words.filter((word) => !fit(row.label, word) && !fit(row.help, word));
    const choices = row.choices.filter((choice) => unexplained.some((word) => fit(choice, word)));
    return choices.length ? choices.slice(0, MOST_CHOICES).join(', ') : row.help;
}

/** The rows that have every word of `query`, best first, or else in the order of the page. */
export function findSettings(rows: SettingRow[], query: string): FoundSetting[] {
    const words = wordsOf(query);
    if (!words.length) return [];
    return rows
        .map((row, index) => ({ row, index, score: score(row, words) }))
        .filter((match) => match.score > 0)
        .sort((a, b) => b.score - a.score || a.index - b.index)
        .map(({ row }) => ({ row, detail: detailOf(row, words) }));
}

/** What was found, section by section: the one with the best match first. */
export function bySection(found: FoundSetting[]): FoundSection[] {
    const sections = new Map<string, FoundSection>();
    for (const setting of found) {
        const { section, sectionLabel } = setting.row;
        const group = sections.get(section) ?? { section, label: sectionLabel, found: [] };
        group.found.push(setting);
        sections.set(section, group);
    }
    return [...sections.values()];
}

/** `text` cut where the words of `query` are in it, to mark them. The pieces together are `text`. */
export function markedPieces(text: string, query: string): Piece[] {
    const { plain, from } = fold(text);
    const hits = Array.from({ length: text.length }, () => false);
    for (const word of wordsOf(query)) {
        for (const { at } of placesOf(plain, word)) hits.fill(true, from[at], from[at + word.length] ?? text.length);
    }
    const pieces: Piece[] = [];
    for (let at = 0; at < text.length; at++) {
        const last = pieces.at(-1);
        if (last?.hit === hits[at]) last.text += text[at];
        else pieces.push({ text: text[at], hit: hits[at] });
    }
    return pieces;
}

/** Which result is highlighted: the one that was, wherever it is now, or else the first. */
export function highlighted(found: FoundSetting[], id: string): number {
    return Math.max(
        0,
        found.findIndex(({ row }) => row.id === id),
    );
}

/** What a search says it found, for the one line under the field. */
export function foundText(count: number, query: string): string {
    if (!count) return `No settings match “${query.trim()}”.`;
    return count === 1 ? '1 setting found.' : `${count} settings found.`;
}
