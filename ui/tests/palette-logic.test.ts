import { expect, test } from 'vitest';
import { Palette } from '../palette-logic.ts';
import { agent, archivedTask, project } from './fixtures.ts';
import { shortcutsFrom } from '../shortcuts-logic.ts';

const shortcuts = shortcutsFrom({});

const projects = [project({ id: 'shop', name: 'shop', base_branch: 'main' }), project({ id: 'blog', name: 'blog', base_branch: 'develop' })];
const agents = [
    agent({ id: 'a1', project_id: 'shop', title: 'Fix the checkout total', created_at: '2026-12-15T10:00:00+01:00' }),
    agent({ id: 'a2', project_id: 'blog', title: 'Add an RSS feed', created_at: '2026-12-16T10:00:00+01:00' }),
    agent({ id: 'a3', project_id: 'shop', title: 'Explain how checkout works', created_at: '2026-12-14T10:00:00+01:00' }),
];

test('before anything is typed ⌘K offers actions, a new task per project and the newest tasks', () => {
    const items = Palette.mainItems(shortcuts, projects, agents, '');
    expect(items.map((item) => item.label)).toEqual([
        'New task',
        'Add project…',
        'New project…',
        'Open Mail',
        'Open Webhooks',
        'Open Requests',
        'Open Services',
        'Open Settings',
        'Open Setup',
        'Usage history',
        'Keyboard shortcuts',
        'New task in shop',
        'New task in blog',
        'Add an RSS feed',
        'Fix the checkout total',
        'Explain how checkout works',
    ]);
    expect(items.find((item) => item.label === 'Add an RSS feed')?.hint).toBe('blog');
});

test('typing keeps the items with every word, best matches of each group first', () => {
    const labels = (query: string) => Palette.mainItems(shortcuts, projects, agents, query).map((item) => item.label);
    expect(labels('checkout')).toEqual(['Fix the checkout total', 'Explain how checkout works']);
    expect(labels('explain checkout')).toEqual(['Explain how checkout works']);
    expect(labels('blog')).toEqual(['New task in blog', 'Code map of blog', 'Add an RSS feed']);
    expect(labels('set')).toEqual(['Open Settings', 'Open Setup']);
    expect(labels('nothing like this')).toEqual([]);
});

test('⌘K offers a chat without a project, named as such', () => {
    const scratch = project({ id: 'scratch', name: 'No project', scratch: true });
    const item = Palette.mainItems(shortcuts, [...projects, scratch], [], '').find((candidate) => candidate.target.kind === 'project' && candidate.target.id === 'scratch');
    expect(item?.label).toBe('New chat without a project');
    expect(Palette.mainItems(shortcuts, [...projects, scratch], [], 'without project').map((candidate) => candidate.label)).toContain('New chat without a project');
});

test('a match at the start, then at a word start, scores higher than one inside a word', () => {
    expect(Palette.score('Settings', 'set')).toBeGreaterThan(Palette.score('Open Settings', 'set'));
    expect(Palette.score('Open Settings', 'set')).toBeGreaterThan(Palette.score('Reset', 'set'));
    expect(Palette.score('Reset', 'xyz')).toBe(0);
});

test('a typed path is split into its folder and the start of a name', () => {
    expect(Palette.isPath('~/code')).toBe(true);
    expect(Palette.isPath('/Users')).toBe(true);
    expect(Palette.isPath('shop')).toBe(false);
    expect(Palette.splitPath('~/code/sh')).toEqual({ dir: '~/code/', prefix: 'sh' });
    expect(Palette.splitPath('/Users/me/')).toEqual({ dir: '/Users/me/', prefix: '' });
    expect(Palette.splitPath('~')).toEqual({ dir: '~/', prefix: '' });
    expect(Palette.splitPath('/')).toEqual({ dir: '/', prefix: '' });
});

test('Add project offers the projects Claude Code worked in, or the folders of a typed path, and always Finder', () => {
    const found = [
        { path: '/Users/me/code/api', name: 'api', remote: 'github.com/me/api', last_used: '2026-12-16T10:00:00+01:00' },
        { path: '/Users/me/code/docs', name: 'docs', remote: '', last_used: '2026-12-15T10:00:00+01:00' },
    ];
    const plain = Palette.addItems(found, '', []);
    expect(plain.map((item) => [item.label, item.hint])).toEqual([
        ['api', 'github.com/me/api'],
        ['docs', '~/code/docs'],
        ['Choose a folder…', 'In Finder'],
    ]);
    expect(Palette.addItems(found, 'doc', []).map((item) => item.label)).toEqual(['docs', 'Choose a folder…']);

    const folders = [
        { name: 'shop', path: '/Users/me/code/shop', repository: true },
        { name: 'sites', path: '/Users/me/code/sites', repository: false },
    ];
    const typed = Palette.addItems(found, '~/code/s', folders);
    expect(
        typed.map((item) => [item.label, Palette.keyHints('add', item, '~/code/s')[1]?.does]),
        'the foot says what Enter does',
    ).toEqual([
        ['shop', 'Add'],
        ['sites', 'Open'],
        ['Choose a folder…', 'Open'],
    ]);
    const fresh = Palette.addItems(found, '~/code/zoo', []);
    expect(
        fresh.map((item) => [item.label, Palette.keyHints('add', item, '~/code/zoo')[1]?.does]),
        'a name no folder starts with',
    ).toEqual([
        ['Create “zoo”', 'Create'],
        ['Choose a folder…', 'Open'],
    ]);
    expect(fresh[0]?.target).toEqual({ kind: 'create', path: '~/code/zoo' });
    expect(
        Palette.addItems(found, '~/code/', []).map((item) => item.label),
        'not before a name is typed',
    ).toEqual(['Choose a folder…']);
});

test('the foot of ⌘K names only keys that do something now', () => {
    const keys = (...given: Parameters<typeof Palette.keyHints>) => Palette.keyHints(...given).map(({ key }) => key);
    const [task] = Palette.mainItems(shortcuts, projects, agents, 'explain');
    expect(keys('main', task, 'explain')).toEqual(['↑↓', '↵', 'esc']);
    expect(keys('main', undefined, 'zzz'), 'nothing to pick').toEqual(['esc']);
    expect(keys('add', undefined, ''), 'back to the main list').toEqual(['⌫', 'esc']);
    const [folder] = Palette.addItems([], '~/s', [{ name: 'shop', path: '/Users/me/shop', repository: false }]);
    expect(keys('add', folder, '~/s')).toEqual(['↑↓', '↵', '⇥', 'esc']);
});

test('moving through the list wraps around at either end', () => {
    expect(Palette.move(0, -1, 3)).toBe(2);
    expect(Palette.move(2, 1, 3)).toBe(0);
    expect(Palette.move(1, 1, 3)).toBe(2);
    expect(Palette.move(0, 1, 0)).toBe(0);
});

test('⌘K finds archived tasks once something is typed, after the tasks in the list', () => {
    const archived = [archivedTask({ id: 'old', project_id: 'shop', title: 'Old checkout experiment', branch: 'vixen/old-checkout' })];
    expect(Palette.mainItems(shortcuts, projects, agents, '', archived).some((item) => item.group === 'Archived')).toBe(false);
    const items = Palette.mainItems(shortcuts, projects, agents, 'checkout', archived);
    expect(items.map((item) => item.label)).toEqual(['Fix the checkout total', 'Explain how checkout works', 'Old checkout experiment']);
    expect(items.at(-1)).toMatchObject({ group: 'Archived', hint: 'shop · vixen/old-checkout', target: { kind: 'task', id: 'old' } });
});

test('⌘K lists the places in conversations a search found last, saying who said it, and skips tasks it doesn’t know', () => {
    const archived = [archivedTask({ id: 'old', project_id: 'shop', title: 'Old checkout experiment' })];
    const hits = [
        { id: agents[0]!.id, entry: 4, who: 'Edit', snippet: 'database/migrations/billing.sql' },
        { id: 'old', entry: 0, who: 'user', snippet: 'Change the billing migration' },
        { id: 'gone', entry: 1, who: 'assistant', snippet: 'billing' },
    ];
    const items = Palette.mainItems(shortcuts, projects, agents, 'billing', archived, hits);
    expect(items.map((item) => [item.group, item.label, item.hint])).toEqual([
        ['In conversations', agents[0]!.title, 'Edit: database/migrations/billing.sql'],
        ['In conversations', 'Old checkout experiment', 'You: Change the billing migration'],
    ]);
    expect(items[1]?.target).toEqual({ kind: 'entry', id: 'old', entry: 0 });
    expect(Palette.speaker('assistant')).toBe('Agent');
});

test('⌘K offers each project’s code map once something is typed', () => {
    expect(Palette.mainItems(shortcuts, projects, agents, '').some((item) => item.target.kind === 'code-map')).toBe(false);
    const items = Palette.mainItems(shortcuts, projects, agents, 'code map shop');
    expect(items.map((item) => item.label)).toEqual(['Code map of shop']);
    expect(items[0]?.target).toEqual({ kind: 'code-map', id: 'shop', name: 'shop' });
});

test('⌘K offers the open task’s own actions first, with their keys', () => {
    const own = [{ id: 'migrate', name: 'Run migrations', command: 'make migrate', shortcut: '⇧⌘M' }];
    const [first] = Palette.mainItems(shortcuts, [], [], '', [], [], own);
    expect(first).toMatchObject({ group: 'Run in this task', label: 'Run migrations', hint: 'make migrate', shortcut: '⇧⌘M', target: { kind: 'run-action', id: 'migrate' } });
    expect(Palette.mainItems(shortcuts, [], [], 'migr', [], [], own).map((item) => item.label)).toEqual(['Run migrations']);
    expect(
        Palette.mainItems(shortcuts, [], [], '').some((item) => item.target.kind === 'run-action'),
        'without an open task',
    ).toBe(false);
});

test('⌘K shows the shortcuts as the user changed them', () => {
    const changed = shortcutsFrom({ mail: '⇧⌘E', services: '' });
    const shown = Object.fromEntries(Palette.mainItems(changed, [], [], '').map((item) => [item.key, item.shortcut]));
    expect([shown.mail, shown.services, shown.webhooks]).toEqual(['⇧⌘E', '', '⌘4']);
});

test('settings come last in ⌘K, and never push a task out of a list that fits', () => {
    const row = { id: 'x', section: 'git', sectionLabel: 'Git', provider: '', group: 'Git', label: 'Merge checkout', help: '', choices: [], words: '' };
    const setting = { key: 'setting:x', group: 'Settings', label: row.label, hint: 'Git', shortcut: '', target: { kind: 'setting' as const, row } };
    const labels = Palette.mainItems(shortcuts, projects, agents, 'checkout', [], [], [], [setting]).map((item) => item.label);
    expect(labels).toEqual(['Fix the checkout total', 'Explain how checkout works', 'Merge checkout']);

    const many = Array.from({ length: 80 }, (_, index) => agent({ id: `t${index}`, project_id: 'shop', title: `Checkout ${index}` }));
    const items = Palette.mainItems(shortcuts, projects, many, 'checkout', [], [], [], [setting]);
    expect(items).toHaveLength(50);
    expect(items.at(-1)?.label, 'still there under a long list').toBe('Merge checkout');
});

test('⌘K puts the open task on hold, snoozes it or brings it back, and offers nothing while it is busy', () => {
    const now = new Date(2026, 11, 16, 10);
    const items = Palette.holdItems('a1', false, true, '⇧⌘H', now);
    expect(items.map((item) => item.label)).toEqual(['Put on hold', 'Snooze: in 1 hour', 'Snooze: this evening', 'Snooze: tomorrow morning', 'Snooze: next Monday']);
    expect(items[0]).toMatchObject({ shortcut: '⇧⌘H', target: { kind: 'hold', id: 'a1', until: null } });
    expect(Palette.holdItems('a1', false, false, '⇧⌘H', now)).toEqual([]);
    expect(Palette.holdItems('a1', true, false, '⇧⌘H', now).map((item) => item.target)).toEqual([{ kind: 'hold', id: 'a1', until: 'back' }]);
    const found = Palette.mainItems(shortcuts, projects, agents, 'snooze monday', [], [], [], [], items);
    expect(found.map((item) => item.label)).toEqual(['Snooze: next Monday']);
});
