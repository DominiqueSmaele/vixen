import { expect, test } from 'vitest';
import { actionForKeys, endedNotice, holdersOf, isRunning, keysOfAction, listedActions, runLabel, typedActions, unseenLines, withRun } from '../actions-logic.ts';
import type { ActionRun } from '../rust/ActionRun.ts';
import type { ProjectAction } from '../rust/ProjectAction.ts';
import { project } from './fixtures.ts';

const action = (id: string, fields: Partial<ProjectAction> = {}): ProjectAction => ({ id, name: `Run ${id}`, command: `make ${id}`, shortcut: '', ...fields });
const run = (id: string, fields: Partial<ActionRun> = {}): ActionRun => ({ action_id: id, name: `Run ${id}`, command: `make ${id}`, state: 'running', exit_code: null, ...fields });

test('a run says how it stands, and one told to stop still counts as running', () => {
    expect([run('a'), run('a', { state: 'stopping' }), run('a', { state: 'failed' })].map(isRunning)).toEqual([true, true, false]);
    expect(isRunning(undefined), 'one that never ran').toBe(false);
    expect((['running', 'stopping', 'succeeded', 'failed', 'stopped'] as const).map((state) => runLabel(run('a', { state })))).toEqual([
        'Running…',
        'Stopping…',
        'Done',
        'Failed',
        'Stopped',
    ]);
});

test('a run that ended out of sight is told of, except when the user stopped it', () => {
    expect(endedNotice(run('seed', { state: 'succeeded' }))).toBe('“Run seed” is done.');
    expect(endedNotice(run('seed', { state: 'failed', exit_code: 2 }))).toBe('“Run seed” failed with exit code 2.');
    expect(endedNotice(run('seed', { state: 'failed' })), 'ended by a signal').toBe('“Run seed” failed.');
    expect(endedNotice(run('seed', { state: 'stopped' }))).toBe(null);
    expect(endedNotice(run('seed'))).toBe(null);
});

test('only the latest run of each action is kept', () => {
    const runs = withRun([run('a', { state: 'failed' }), run('b')], run('a'));
    expect(runs.map((kept) => [kept.action_id, kept.state])).toEqual([
        ['b', 'running'],
        ['a', 'running'],
    ]);
});

test('an action removed from the settings stays listed while it runs, so it can be stopped', () => {
    const listed = (...runs: ActionRun[]) => listedActions([action('test')], runs).map((shown) => shown.id);
    expect(listed(run('seed'), run('test'))).toEqual(['test', 'seed']);
    expect(listed(run('seed', { state: 'stopping' }))).toEqual(['test', 'seed']);
    expect(listed(run('seed', { state: 'succeeded' })), 'gone once it ended').toEqual(['test']);
});

test('keys start their action, and in the terminal only with ⌘', () => {
    const actions = [action('migrate', { shortcut: '⇧⌘M' }), action('seed', { shortcut: '⌃G' }), action('test')];
    expect(actionForKeys(actions, '⇧⌘M', false)?.id).toBe('migrate');
    expect(actionForKeys(actions, '⇧⌘M', true)?.id).toBe('migrate');
    expect(actionForKeys(actions, '⌃G', false)?.id).toBe('seed');
    expect(actionForKeys(actions, '⌃G', true), 'the shell’s own').toBe(null);
    expect(actionForKeys(actions, '', false), 'an action without keys is never meant').toBe(null);
});

test('keys that can’t work, put in the file by hand, start nothing', () => {
    for (const shortcut of ['⌘C', '⌘,', 'M', '⌘Q', 'nonsense']) {
        expect(keysOfAction(action('a', { shortcut })), shortcut).toBe('');
        expect(actionForKeys([action('a', { shortcut })], shortcut, false), shortcut).toBe(null);
    }
});

test('the actions that have keys are found in every project', () => {
    const shop = project({ id: 'shop', settings: { ...project().settings, actions: [action('migrate', { shortcut: '⇧⌘M' })] } });
    const blog = project({ id: 'blog', settings: { ...project().settings, actions: [action('seed', { shortcut: '⇧⌘M' }), action('test')] } });
    expect(holdersOf([shop, blog], '⇧⌘M').map((held) => [held.project.id, held.action.id])).toEqual([
        ['shop', 'migrate'],
        ['blog', 'seed'],
    ]);
    expect(holdersOf([shop, blog], ''), 'none of those without keys').toEqual([]);
});

test('lines that came both with the output and as an event show once', () => {
    expect(unseenLines(3, { from: 3, lines: ['d'] })).toEqual(['d']);
    expect(unseenLines(3, { from: 2, lines: ['c', 'd'] })).toEqual(['d']);
    expect(unseenLines(3, { from: 0, lines: ['a', 'b'] })).toEqual([]);
});

test('typed actions are trimmed, and rows left empty are dropped', () => {
    expect(typedActions([action('a', { name: ' Seed ', command: ' make seed\n' }), action('b', { name: ' ', command: '' }), action('c', { name: '', command: 'x' })])).toEqual([
        action('a', { name: 'Seed', command: 'make seed' }),
        action('c', { name: '', command: 'x' }),
    ]);
});
