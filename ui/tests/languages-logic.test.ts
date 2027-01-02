import { expect, test } from 'vitest';
import type { PhpView } from '../rust/PhpView.ts';
import type { ProjectLanguage } from '../rust/ProjectLanguage.ts';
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

const node = (change: Partial<ProjectLanguage> = {}): ProjectLanguage => ({
    id: 'node',
    name: 'Node',
    asked: null,
    pick: null,
    state: 'shell',
    version: null,
    options: [],
    install: null,
    ...change,
});
const asked = { file: '.nvmrc', text: '22', understood: true };

test('a project’s language says what was asked, where, and what runs', () => {
    const text = (change: Partial<ProjectLanguage>) => Logic.projectLanguageText(node(change));
    expect(text({})).toBe('Runs your login shell’s.');
    expect(text({ asked, state: 'own', version: '22.14.0 from nvm' })).toBe('Asks for 22 in .nvmrc. Runs 22.14.0 from nvm.');
    expect(text({ asked, state: 'shell_fits', version: '22.14.0' })).toBe('Asks for 22 in .nvmrc. Runs your login shell’s 22.14.0.');
    expect(text({ asked, state: 'none_fits' })).toBe('Asks for 22 in .nvmrc, which isn’t installed. Runs your login shell’s.');
    expect(text({ asked: { ...asked, understood: false } })).toBe('Asks for 22 in .nvmrc, which Vixen can’t read. Runs your login shell’s.');
});

test('a pick says what it overrules, and one that’s gone that nothing runs', () => {
    const text = (change: Partial<ProjectLanguage>) => Logic.projectLanguageText(node(change));
    expect(text({ asked, pick: 'homebrew:20', state: 'own', version: '20.1.0 from Homebrew' })).toBe('Asks for 22 in .nvmrc. Runs your pick, 20.1.0 from Homebrew.');
    expect(text({ asked, pick: 'shell' })).toBe('Asks for 22 in .nvmrc. Runs your login shell’s.');
    const gone = node({ pick: 'homebrew:20', state: 'gone' });
    expect(Logic.projectLanguageText(gone)).toBe('The version you picked isn’t installed, so nothing runs.');
    expect(Logic.isMissing(gone)).toBe(true);
    expect(Logic.isMissing(node())).toBe(false);
});

test('a project’s picks change one language at a time, and follow the project without one', () => {
    expect(Logic.withPick({ php: 'herd:8.3', rust: 'later' }, 'node', 'nvm:22.14.0')).toEqual({ php: 'herd:8.3', rust: 'later', node: 'nvm:22.14.0' });
    expect(Logic.withPick({ php: 'herd:8.3', node: 'shell' }, 'node', Logic.FOLLOW)).toEqual({ php: 'herd:8.3' });
    expect(Logic.pickOptions(node({ options: [{ id: 'nvm:22.14.0', label: '22.14.0 from nvm' }] })).map((option) => option.value)).toEqual(['', 'shell', 'nvm:22.14.0']);
});

const php = (state: 'missing' | 'added' | 'own', xdebug: boolean | null = null): PhpView => ({
    version: '8.4.5',
    settings: { limits: {}, xdebug },
    own: { memory_limit: '128M' },
    extensions: [{ id: 'xdebug', name: 'Xdebug', state, job: null }],
    loaded: [],
});

test('an empty PHP setting shows PHP’s own value, and is left to PHP when saved', () => {
    expect(Logic.PHP_LIMITS.map((limit) => Logic.phpPlaceholder(php('missing'), limit))).toEqual(['128M, PHP’s own', 'Such as 64M', 'Such as 64M', 'Such as 60']);
    expect(Logic.phpSettings({ memory_limit: ' 1G ', post_max_size: ' ' }, null, php('missing', false))).toEqual({ limits: { memory_limit: '1G' }, xdebug: false });
});

test('Xdebug has a switch only where there is one, on unless it was switched off', () => {
    expect(Logic.xdebugOn(php('missing', true))).toBeNull();
    expect(Logic.xdebugOn(php('own'))).toBe(true);
    expect(Logic.xdebugOn(php('added', false))).toBe(false);
});

test('saving leaves Xdebug as PHP’s own files have it unless its switch was used', () => {
    expect(Logic.phpSettings({}, true, php('own')).xdebug).toBeNull();
    expect(Logic.phpSettings({}, false, php('own')).xdebug).toBe(false);
    expect(Logic.phpSettings({}, true, php('added', false)).xdebug).toBe(true);
});

test('a language says how many versions it has, and how many have an update', () => {
    const version = languageVersion();
    const summary = (...versions: (typeof version)[]) => Logic.languageSummary(language('php', 'PHP', { versions }));
    expect([summary(), summary(version), summary(version, { ...version, update: '8.3.2' })]).toEqual(['Not installed', '1 version', '2 versions · 1 to update']);
});
