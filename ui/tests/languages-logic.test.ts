import { expect, test } from 'vitest';
import * as Logic from '../languages-logic.ts';
import { language, languageVersion } from './fixtures.ts';

test('a version says what runs on it and until when Homebrew has it', () => {
    expect(Logic.versionNotes(languageVersion())).toEqual([]);
    expect(Logic.versionNotes(languageVersion({ used_by: ['Your login shell', 'Shop', 'Blog'], drops_on: '2027-12-31' }))).toEqual([
        'Used by your login shell, Shop and Blog',
        'In Homebrew until 31 December 2027',
    ]);
    expect(Logic.versionNotes(languageVersion({ dropped: true, drops_on: '2026-10-28' }))).toEqual(['No longer in Homebrew, so it gets no updates']);
});

test('another tool’s versions stay folded away unless something runs on them', () => {
    const nvm = (major: number, used_by: string[] = []) => languageVersion({ id: `nvm:${major}.1.0`, managed: false, used_by });
    const node = language('node', 'Node', { versions: [languageVersion(), nvm(24), nvm(20, ['Shop']), nvm(18)] });
    const folded = Logic.versionsToShow(node, false);
    expect(folded.shown.map((version) => version.id)).toEqual(['homebrew:22', 'nvm:20.1.0']);
    expect(folded.hidden).toBe(2);
    expect(Logic.versionsToShow(node, true)).toEqual({ shown: node.versions, hidden: 0 });
});

test('a version at work says Homebrew’s latest step, and a failed one can be tried again', () => {
    expect(Logic.jobText({ state: 'waiting' })).toBe('Waiting for Homebrew…');
    expect(Logic.jobText({ state: 'installing', message: '' })).toBe('Installing…');
    expect(Logic.jobText({ state: 'removing', message: 'Uninstalling node@22' })).toBe('Removing… Uninstalling node@22');
    expect(Logic.isBusy({ state: 'waiting' })).toBe(true);
    expect(Logic.isBusy({ state: 'failed', message: 'No space left.' })).toBe(false);
    expect(Logic.isBusy(null)).toBe(false);
});

test('an update that moves to another line says so, and a version in use asks first', () => {
    expect(Logic.updateLabel(languageVersion({ update: '22.15.0' }))).toBe('Update');
    expect(Logic.updateLabel(languageVersion({ update: '26.1.0', moves_to: '26' }))).toBe('Update to 26');
    expect(Logic.inUseWarning(languageVersion())).toBeNull();
    expect(Logic.inUseWarning(languageVersion({ used_by: ['Shop'] }))).toBe('Shop runs on it.');
    expect(Logic.inUseWarning(languageVersion({ used_by: ['Shop', 'Blog'] }))).toBe('Shop and Blog run on it.');
});
