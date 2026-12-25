import { expect, test } from 'vitest';
import { dictateAt, type Dictated, dictationLabel, followEdit, hearWords } from '../dictation-logic.ts';
import { dictationLanguages } from '../settings-logic.ts';
import { actionFor, shortcutsFrom } from '../shortcuts-logic.ts';

/** Dictate into `text`, whose | is the caret, and give the message after each thing heard. */
function dictate(text: string, ...heard: string[]): string[] {
    let caret = text.indexOf('|');
    let dictated = dictateAt(text.replace('|', ''), caret);
    return heard.map((words) => {
        ({ dictated, caret } = hearWords(dictated, words, caret));
        return `${dictated.value.slice(0, caret)}|${dictated.value.slice(caret)}`;
    });
}

/** The user changes the message to `value`, and then more is heard. */
function editThenHear(dictated: Dictated, value: string, heard: string): string {
    return hearWords(followEdit(dictated, value), heard, value.length).dictated.value;
}

test('words appear at the caret and what macOS changes its mind about is replaced', () => {
    expect(dictate('|', 'Wreck a', 'Recognise speech')).toEqual(['Wreck a|', 'Recognise speech|']);
    expect(dictate('Fix |now', 'the login')).toEqual(['Fix the login |now']);
});

test('spaces go between the words and what is typed, but not before punctuation or in brackets', () => {
    expect(dictate('Fix|', 'the login')).toEqual(['Fix the login|']);
    expect(dictate('Fix|.', 'the login')).toEqual(['Fix the login|.']);
    expect(dictate('(|)', 'maybe')).toEqual(['(maybe|)']);
    expect(dictate('First\n|', 'second')).toEqual(['First\nsecond|']);
});

test('nothing heard changes nothing', () => {
    expect(dictate('Fix |now', '')).toEqual(['Fix |now']);
});

test('a caret the user moved stays at the same words', () => {
    const { dictated } = hearWords(dictateAt('one three', 4), 'two', 4);
    expect(dictated.value).toBe('one two three');
    expect(hearWords(dictated, 'two and a half', 1).caret, 'before the words').toBe(1);
    expect(hearWords(dictated, 'two and a half', 13).caret, 'after them').toBe('one two and a half three'.length);
});

test('typing before the dictated words moves them along', () => {
    const { dictated } = hearWords(dictateAt('login', 5), 'is broken', 5);
    expect(editThenHear(dictated, 'The login is broken', 'is broken again')).toBe('The login is broken again');
});

test('typing after the dictated words leaves both alone', () => {
    const { dictated } = hearWords(dictateAt('Fix now', 4), 'the login', 4);
    expect(editThenHear(dictated, 'Fix the login now!', 'the login page')).toBe('Fix the login page now!');
});

test('words the user corrected stay corrected, and new ones follow', () => {
    const { dictated } = hearWords(dictateAt('', 0), 'fix the log in', 0);
    expect(editThenHear(dictated, 'fix the login', 'fix the log in page')).toBe('fix the login page');
    expect(editThenHear(dictated, 'fix the login', 'Fix the log in page'), 'also when macOS now writes the old ones differently').toBe('fix the login page');
});

test('a line typed right behind the words keeps its place', () => {
    const { dictated } = hearWords(dictateAt('', 0), 'first', 0);
    expect(editThenHear(dictated, 'first\n', 'first second')).toBe('first\nsecond');
});

test('typing before anything is heard keeps what was typed first', () => {
    expect(editThenHear(dictateAt('', 0), 'Hi', 'there')).toBe('Hi there');
});

test('clearing the message does not bring the old words back', () => {
    const { dictated } = hearWords(dictateAt('', 0), 'never mind', 0);
    expect(editThenHear(dictated, '', 'never mind start over')).toBe('start over');
    expect(editThenHear(dictated, '', 'never mind')).toBe('');
});

test('languages without spaces also go on after a correction', () => {
    const { dictated } = hearWords(dictateAt('', 0), '東京へ', 0);
    expect(editThenHear(dictated, '京都へ', '東京へ行く')).toBe('京都へ行く');
});

test('the button names what it does and shows that it listens', () => {
    expect(dictationLabel('off')).toEqual({ title: 'Dictate', label: '' });
    expect(dictationLabel('listening')).toEqual({ title: 'Stop dictating', label: 'Listening' });
});

test('dictation has a shortcut that can be changed', () => {
    const press = { key: 'd', code: 'KeyD', metaKey: true, shiftKey: true, altKey: false, ctrlKey: false };
    expect(actionFor(press, shortcutsFrom({}))).toBe('dictate');
    expect(actionFor(press, shortcutsFrom({ dictate: 'F5' }))).toBe(null);
});

test('Settings offers the Mac’s language first and keeps one macOS hasn’t named yet', () => {
    const dutch = { id: 'nl-BE', name: 'Dutch (Belgium)' };
    expect(dictationLanguages([dutch], 'nl-BE').map(({ label }) => label)).toEqual(['The Mac’s language', 'Dutch (Belgium)']);
    expect(dictationLanguages([], 'nl-BE').map(({ value }) => value)).toEqual(['', 'nl-BE']);
});
