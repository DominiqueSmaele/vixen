import { expect, test } from 'vitest';
import { Archive } from '../archive-logic.ts';
import { archivedTask, project } from './fixtures.ts';

const projects = [project({ id: 'shop', name: 'shop' }), project({ id: 'blog', name: 'blog' })];
const tasks = [
    archivedTask({
        id: 'older',
        project_id: 'shop',
        title: 'Fix the checkout total',
        branch: 'vixen/fix-the-checkout-total',
        archived: { at: '2026-12-10T09:00:00+01:00', work: null },
        text: 'The total forgot the shipping costs.\nGot it, I added them to the sum.',
    }),
    archivedTask({
        id: 'newer',
        project_id: 'blog',
        title: 'Add an RSS feed',
        branch: 'vixen/rss',
        archived: { at: '2026-12-16T09:00:00+01:00', work: null },
        text: 'Add a feed for the posts. Done: feed.xml lists the last twenty posts.',
    }),
];
const found = (query: string) => Archive.searchArchived(tasks, projects, query).map((task) => task.id);

test('the archive lists the most recently archived task first', () => {
    expect(found('')).toEqual(['newer', 'older']);
});

test('the archive search finds tasks by title, branch, project and conversation, needing every word', () => {
    expect(found('checkout')).toEqual(['older']);
    expect(found('RSS'), 'any case').toEqual(['newer']);
    expect(found('fix-the-checkout'), 'by branch').toEqual(['older']);
    expect(found('blog'), 'by project').toEqual(['newer']);
    expect(found('shipping'), 'by what was said').toEqual(['older']);
    expect(found('feed twenty')).toEqual(['newer']);
    expect(found('feed shipping'), 'every word must be there').toEqual([]);
});

test('a search hit in the conversation shows the words around it', () => {
    const older = tasks[0];
    expect(Archive.matchSnippet(older, 'shipping')).toBe('The total forgot the shipping costs. Got it, I added them to the sum.');
    expect(Archive.matchSnippet(older, 'checkout'), 'the title says it already').toBeNull();
    expect(Archive.matchSnippet(older, ''), 'nothing searched').toBeNull();
    const long = archivedTask({ text: `${'a '.repeat(60)}needle${' b'.repeat(60)}` });
    expect(Archive.matchSnippet(long, 'needle')).toMatch(/^….*needle.*…$/);
    const markdown = archivedTask({ text: 'I added a **confirmation page** at `/confirm`.' });
    expect(Archive.matchSnippet(markdown, 'confirm')).toBe('I added a confirmation page at /confirm.');
});

test('a task whose branch is gone cannot be restored, unless it never had a worktree', () => {
    const gone = archivedTask({ branch: 'vixen/gone', branch_exists: false });
    expect(Archive.canRestore(gone)).toBe(false);
    expect(Archive.archivedNote(gone)).toBe("Its branch vixen/gone is gone, so it can't be restored.");
    expect(Archive.archivedNote({ ...gone, merged: true }), 'merged here, its branch went with the merge').toBe('Merged. Its conversation is kept.');
    const waited = archivedTask({ base_commit: '', branch_exists: false, status: 'queued' });
    expect(Archive.canRestore(waited)).toBe(true);
    expect(Archive.archivedNote(waited)).toBe('Its conversation is kept. Restore it to carry on.');
    expect(Archive.canRestore(archivedTask())).toBe(true);
    expect(Archive.archivedNote(archivedTask({ branch: 'vixen/kept' }))).toBe('Its branch vixen/kept and conversation are kept.');
});

test('an archived task is drawn as an agent that runs nothing', () => {
    const view = Archive.asAgentView(archivedTask({ id: 'x', text: 'said' }));
    expect(view).toMatchObject({ id: 'x', running: false, dev_server: false, pending_permissions: 0 });
    expect('text' in view).toBe(false);
    expect(Archive.without(tasks, 'older').map((task) => task.id)).toEqual(['newer']);
});

test('a worker is listed in the archive only while its lead is not archived', () => {
    const lead = archivedTask({ id: 'lead' });
    const worker = archivedTask({ id: 'worker', parent_id: 'lead' });
    const listed = Archive.withArchived([lead], worker);
    expect(listed.map((task) => task.id)).toEqual(['lead', 'worker']);
    expect(Archive.withArchived(listed, { ...worker, with_its_task: true })).toEqual([lead]);
    expect(Archive.withArchived([lead], { ...lead }).length, 'listed once').toBe(1);
});

test('a task archived again while its restore was answered is told from one that is on its way out', () => {
    const task = archivedTask({ id: 'a' });
    expect(Archive.archivedAgain([task], task), 'not taken out yet').toBe(false);
    expect(Archive.archivedAgain([], task), 'restored').toBe(false);
    expect(Archive.archivedAgain([{ ...task }], task), 'its worktree could not be made').toBe(true);
});

test('clean up finds the tasks archived more than thirty days ago', () => {
    const now = Date.parse('2026-12-18T12:00:00Z');
    const at = (iso: string) => archivedTask({ id: iso, archived: { at: iso, work: null } });
    const old = at('2026-11-17T11:00:00Z');
    const found = Archive.archivedBefore([old, at('2026-11-19T12:00:00Z'), archivedTask({ id: 'never', archived: null })], 30, now);
    expect(found.map((task) => task.id)).toEqual([old.id]);
});

test('clean up keeps tasks whose archive date can’t be right', () => {
    const now = Date.parse('2026-12-18T12:00:00Z');
    const at = (iso: string) => archivedTask({ id: iso, created_at: '2026-10-01T12:00:00Z', archived: { at: iso, work: null } });
    const found = Archive.archivedBefore([at('2001-01-01T00:00:00Z'), at('2030-01-01T00:00:00Z'), at('last spring'), at('2026-10-02T12:00:00Z')], 30, now);
    expect(found.map((task) => task.id)).toEqual(['2026-10-02T12:00:00Z']);
});
