import { expect, test } from 'vitest';
import { bySection, findSettings, foundText, highlighted, markedPieces, type SettingRow } from '../settings-search-logic.ts';

const row = (fields: Partial<SettingRow> & Pick<SettingRow, 'label'>): SettingRow => ({
    id: fields.label,
    section: 'general',
    sectionLabel: 'General',
    provider: '',
    group: 'General',
    help: '',
    choices: [],
    words: '',
    ...fields,
});

const rows = [
    row({ label: 'Appearance', choices: ['System', 'Light', 'Dark'], words: 'dark mode theme' }),
    row({ label: 'Terminal position', help: 'Where the built-in terminal opens in a task.', choices: ['Side', 'Bottom'] }),
    row({ label: 'Interface text', group: 'Look', words: 'font size' }),
    row({ label: 'Code font', group: 'Look', help: 'For code and the terminal.' }),
    row({ label: 'Terminal', group: 'Apps', help: 'Used by “Open in Terminal”.' }),
    row({ label: 'Merge pull requests', section: 'git', sectionLabel: 'Git', group: 'Commits and pull requests', choices: ['Automatic', 'Merge commit', 'Squash', 'Rebase'] }),
    row({ label: 'Don’t résumé', section: 'agents', sectionLabel: 'Agents', group: 'Tasks', help: 'Wait for the limit.' }),
];
const labels = (query: string) => findSettings(rows, query).map(({ row: found }) => found.label);

test('a setting is found by its label, help, group, section, choices and extra words', () => {
    expect(labels('appearance')).toEqual(['Appearance']);
    expect(labels('built-in')).toEqual(['Terminal position']);
    expect(labels('apps')).toEqual(['Terminal']);
    expect(labels('git')).toEqual(['Merge pull requests']);
    expect(labels('squash')).toEqual(['Merge pull requests']);
    expect(labels('dark mode')).toEqual(['Appearance']);
});

test('case, accents, curly quotes and the order of the words don’t matter', () => {
    for (const query of ['RESUME', 'résumé', 're\u0301sume\u0301', "don't resume", 'resume don’t']) expect(labels(query), query).toEqual(['Don’t résumé']);
    expect(labels('  pull   MERGE ')).toEqual(['Merge pull requests']);
});

test('every typed word must match', () => {
    expect(labels('terminal squash')).toEqual([]);
    expect(labels('squash merge')).toEqual(['Merge pull requests']);
    expect(labels('')).toEqual([]);
    expect(labels('   ')).toEqual([]);
});

test('matches in the label come first, the exact label before all, then choices, words and help', () => {
    expect(labels('terminal')).toEqual(['Terminal', 'Terminal position', 'Code font']);
    expect(labels('font')).toEqual(['Code font', 'Interface text']);
});

test('one or two letters only match the start of a word', () => {
    expect(labels('ai')).toEqual([]);
    expect(labels('re')).toEqual(['Merge pull requests', 'Don’t résumé']);
    expect(labels('ebase')).toEqual(['Merge pull requests']);
});

test('a result says which choice matched, or else its help', () => {
    const detail = (query: string) => findSettings(rows, query)[0].detail;
    expect(detail('squash')).toBe('Squash');
    expect(detail('merge')).toBe('');
    expect(detail('font code')).toBe('For code and the terminal.');
});

test('results are grouped by section, the one with the best match first', () => {
    const mixed = [
        row({ label: 'Status', help: 'Mail is caught.' }),
        row({ label: 'New mail', section: 'notifications', sectionLabel: 'Notifications' }),
        row({ label: 'Mailbox' }),
    ];
    const groups = bySection(findSettings(mixed, 'mailbox'));
    expect(groups.map((group) => group.label)).toEqual(['General']);
    const all = bySection(findSettings(mixed, 'mail'));
    expect(all.map((group) => [group.label, group.found.map(({ row: found }) => found.label)])).toEqual([
        ['Notifications', ['New mail']],
        ['General', ['Mailbox', 'Status']],
    ]);
});

test('the typed words are marked in the text as it was written', () => {
    const marked = (text: string, query: string) =>
        markedPieces(text, query)
            .map((piece) => (piece.hit ? `[${piece.text}]` : piece.text))
            .join('');
    expect(marked('Merge pull requests', 'PULL merge')).toBe('[Merge] [pull] requests');
    expect(marked('Don’t résumé', "don't resume")).toBe('[Don’t] [résumé]');
    expect(marked('re\u0301sume\u0301 it', 'resume')).toBe('[re\u0301sume\u0301] it');
    expect(marked('👍🏽 İstanbul font', 'font istanbul')).toBe('👍🏽 [İstanbul] [font]');
    expect(marked('Wait for AI', 'ai')).toBe('Wait for [AI]');
    expect(marked('<img src=x>', 'img')).toBe('<[img] src=x>');
    expect(marked('Nothing', '')).toBe('Nothing');
    expect(marked('overlap', 'over overlap')).toBe('[overlap]');
});

test('the highlighted result stays highlighted when others come and go, and the first is when it’s gone', () => {
    const found = findSettings(rows, 'terminal');
    expect(highlighted(found, 'Code font')).toBe(2);
    expect(highlighted(found, 'Appearance')).toBe(0);
    expect(highlighted([], 'Terminal')).toBe(0);
});

test('what was found is said in one short sentence', () => {
    expect(foundText(0, ' zzz ')).toBe('No settings match “zzz”.');
    expect(foundText(1, 'squash')).toBe('1 setting found.');
    expect(foundText(4, 'font')).toBe('4 settings found.');
});
