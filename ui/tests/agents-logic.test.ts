import { expect, test } from 'vitest';
import type { Activity, DiffComment, Family, Sections } from '../agents-logic.ts';
import * as logic from '../agents-logic.ts';
import type { AgentStatus } from '../rust/AgentStatus.ts';
import type { Entry } from '../rust/Entry.ts';
import { agent, call, fileDiff, permission, project, thought, tool } from './fixtures.ts';

test('markdown escapes html before adding any tags', () => {
    const html = logic.renderMarkdown('<script>alert(1)</script> and **bold**');
    expect(!html.includes('<script>')).toBeTruthy();
    expect(html.includes('&lt;script&gt;')).toBeTruthy();
    expect(html.includes('<strong>bold</strong>')).toBeTruthy();
});

test('markdown renders inline code without formatting inside it', () => {
    const html = logic.renderMarkdown('Run `php artisan test **x**` now');
    expect(html.includes('<code>php artisan test **x**</code>'), html).toBeTruthy();
});

test('markdown renders fenced code blocks with their language', () => {
    const html = logic.renderMarkdown('Before\n```php\n$a = "<b>";\n```\nAfter');
    expect(html.includes('<pre class="md-code" data-language="php"><code>$a = &quot;&lt;b&gt;&quot;;</code></pre>'), html).toBeTruthy();
    expect(html.startsWith('<p>Before</p>'), html).toBeTruthy();
    expect(html.endsWith('<p>After</p>'), html).toBeTruthy();
});

test('markdown renders headings, bullet and numbered lists', () => {
    const html = logic.renderMarkdown('## Changes\n- one\n- two\n\n1. first\n2. second');
    expect(html.includes('<h4>Changes</h4>'), html).toBeTruthy();
    expect(html.includes('<ul><li>one</li><li>two</li></ul>'), html).toBeTruthy();
    expect(html.includes('<ol><li>first</li><li>second</li></ol>'), html).toBeTruthy();
});

test('markdown keeps the numbers of a list with blank lines, details or code between its items', () => {
    expect(logic.renderMarkdown('1. A\n\n2. B\n\n3. C')).toBe('<ol><li>A</li><li>B</li><li>C</li></ol>');
    expect(logic.renderMarkdown('1. A\n   - detail\n2. B')).toBe('<ol><li>A</li></ol><ul><li>detail</li></ul><ol start="2"><li>B</li></ol>');
    const split = logic.renderMarkdown('1. Install\n```sh\nnpm ci\n```\n2. Test');
    expect(split.startsWith('<ol><li>Install</li></ol>') && split.endsWith('<ol start="2"><li>Test</li></ol>'), split).toBeTruthy();
    expect(logic.renderMarkdown('- A\n\n1. B'), 'another kind of list is another list').toBe('<ul><li>A</li></ul><ol><li>B</li></ol>');
});

test('markdown renders a block of code indented under a list item, without that indent', () => {
    const html = logic.renderMarkdown('1. Run:\n   ```sh\n   # all of it\n   if x; then\n     npm test\n   fi\n\n   ```\n2. Done');
    expect(html).toContain('<ol><li>Run:</li></ol>');
    expect(html).toContain('data-language="sh"><code># all of it\nif x; then\n  npm test\nfi\n</code>');
    expect(html).toContain('<ol start="2"><li>Done</li></ol>');
    const shown = logic.renderMarkdown('```md\n- a\n  ```\n  b\n  ```\n```\nAfter');
    expect(shown, 'an indented fence in a block that isn’t stays in it').toContain('<code>- a\n  ```\n  b\n  ```</code>');
    expect(shown.endsWith('<p>After</p>'), shown).toBeTruthy();
});

test('the menu names the editor and terminal picked in Settings', () => {
    expect(logic.openInLabel('Zed', 'Editor')).toBe('Open in Zed');
    expect(logic.openInLabel('Visual Studio Code', 'Editor')).toBe('Open in VS Code');
    expect(logic.openInLabel(undefined, 'Editor'), 'before the settings are loaded').toBe('Open in Editor');
});

test('markdown joins indented continuation lines into the list item', () => {
    const html = logic.renderMarkdown('- **Cause:** the box\n  selects nothing');
    expect(html.includes('<li><strong>Cause:</strong> the box selects nothing</li>'), html).toBeTruthy();
});

test('markdown renders pipe tables', () => {
    const html = logic.renderMarkdown('| Part | Effort |\n|---|---|\n| Mail | Easy |\n| GUI | Medium |');
    expect(html.includes('<th>Part</th><th>Effort</th>'), html).toBeTruthy();
    expect(html.includes('<tr><td>Mail</td><td>Easy</td></tr>'), html).toBeTruthy();
    expect(html.includes('<tr><td>GUI</td><td>Medium</td></tr>'), html).toBeTruthy();
});

test('markdown only links http(s) urls', () => {
    const safe = logic.renderMarkdown('[docs](https://laravel.com/docs)');
    expect(safe.includes('<a href="#" data-href="https://laravel.com/docs">docs</a>'), safe).toBeTruthy();

    const unsafe = logic.renderMarkdown('[x](javascript:alert(1))');
    expect(!unsafe.includes('<a'), unsafe).toBeTruthy();
});

test('markdown keeps line breaks inside a paragraph', () => {
    expect(logic.renderMarkdown('one\ntwo')).toBe('<p>one<br>two</p>');
});

test('formats durations', () => {
    expect(logic.formatDuration(4_400)).toBe('4s');
    expect(logic.formatDuration(95_000)).toBe('1m 35s');
    expect(logic.formatDuration(3_900_000)).toBe('1h 05m');
    expect(logic.formatDuration(undefined)).toBe('0s');
});

test('formats token counts', () => {
    expect(logic.formatTokens(950)).toBe('950');
    expect(logic.formatTokens(12_345)).toBe('12k');
    expect(logic.formatTokens(1_234_567)).toBe('1.2M');
    expect(logic.formatTokens(23_456_789)).toBe('23M');
    const tokens = { input: 800, cache_read: 12_000, cache_write: 0, output: 95 };
    expect(logic.tokenTotal(tokens)).toBe(12_895);
    expect(logic.tokenTotal(undefined)).toBe(0);
    expect(logic.tokenBreakdown(tokens)).toBe('800 new input · 12k cached · 95 output');
});

test('the context meter says how full a chat is, and stands out once it is nearly full', () => {
    expect(logic.contextMeter(null), 'before the first reply').toBeNull();
    expect(logic.contextMeter({ used: 0, limit: 1000 })).toBeNull();
    expect(logic.contextMeter({ used: 63_000, limit: 150_000 })).toEqual({
        label: '42%',
        used: '63k of 150k tokens',
        percent: 42,
        high: false,
    });
    expect(logic.contextMeter({ used: 119_999, limit: 150_000 })?.high).toBe(false);
    expect(logic.contextMeter({ used: 120_000, limit: 150_000 })?.high).toBe(true);
    expect(logic.contextMeter({ used: 149_999, limit: 150_000 })?.label, 'not full yet').toBe('99%');
    expect(logic.contextMeter({ used: 399_900, limit: 400_000 }), 'nor do its tokens say it is').toMatchObject({ label: '99%', used: '399k of 400k tokens' });
    expect(logic.contextMeter({ used: 400_000, limit: 400_000 })).toMatchObject({ label: '100%', used: '400k of 400k tokens' });
    expect(logic.contextMeter({ used: 200_000, limit: 150_000 })?.percent, 'never past full').toBe(100);
    expect(logic.contextMeter({ used: 63_000, limit: null }), 'a model of unknown size').toEqual({ label: '63k', used: '63k tokens in this chat', percent: null, high: false });
});

test('a chat can be summarized between turns, and never by asking Gemini', () => {
    expect(logic.summarizeWaits(agent({ status: 'idle' }))).toBe('');
    expect(logic.summarizeWaits(agent({ status: 'failed' }))).toBe('');
    expect(logic.summarizeWaits(agent({ status: 'working' }))).toMatch(/turn ends/);
    expect(logic.summarizeWaits(agent({ status: 'needs_you' }))).toMatch(/turn ends/);
    expect(logic.summarizeWaits(agent({ status: 'idle', limit_wait: { until: 1, whole_plan: true } })), 'summarizing would end the wait').toMatch(/limit resets/);
    expect(logic.summarizeWaits(agent({ status: 'idle', runtime: 'gemini' }))).toBeNull();
});

test('what the code map saved a chat reads as tokens, with dollars from a cent, and says so while it saved nothing', () => {
    expect(logic.savedLabel({ tokens: 120_000, cost_usd: 0.48 })).toBe('120k tokens · $0.48');
    expect(logic.savedLabel({ tokens: 9_900, cost_usd: 0.004 }), 'too little to price').toBe('10k tokens');
    expect(logic.savedLabel({ tokens: 0, cost_usd: 0 })).toBe('Nothing yet');
    expect(logic.savedLabel({ tokens: -500, cost_usd: -0.01 }), 'it read more than lookups stood in for').toBe('Nothing yet');
});

test('formats costs', () => {
    expect(logic.formatCost(0)).toBe('$0');
    expect(logic.formatCost(0.004)).toBe('<$0.01');
    expect(logic.formatCost(1.234)).toBe('$1.23');
});

test('describes every agent status', () => {
    const label = (status: AgentStatus, unseen = false) => logic.statusInfo(agent({ status, unseen }));
    expect(label('preparing')).toStrictEqual({ label: 'Setting up', tone: 'busy' });
    expect(label('working')).toStrictEqual({ label: 'Working', tone: 'busy' });
    expect(label('needs_you')).toStrictEqual({ label: 'Needs you', tone: 'attention' });
    expect(label('failed')).toStrictEqual({ label: 'Failed', tone: 'error' });
    expect(label('idle', true)).toStrictEqual({ label: 'Ready for review', tone: 'ready' });
    expect(label('idle')).toStrictEqual({ label: 'Idle', tone: 'idle' });
    expect(logic.statusInfo(agent({ status: 'idle', limit_wait: { until: 1, whole_plan: true } })).label).toBe('Waiting for the Claude limit');
});

test('a task the Claude limit stopped says when it goes on, with the day unless that is today', () => {
    const now = new Date(2026, 11, 15, 10, 0);
    const label = (at: Date) => logic.limitWaitLabel({ until: at.getTime() / 1000 }, now);
    const time = (at: Date) => at.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    const today = new Date(2026, 11, 15, 15, 4);
    expect(label(today)).toBe(`Stopped at the Claude limit. Goes on at ${time(today)}.`);
    const friday = new Date(2026, 11, 18, 9, 0);
    expect(label(friday)).toBe(`Stopped at the Claude limit. Goes on ${friday.toLocaleDateString([], { weekday: 'long' })} at ${time(friday)}.`);
    expect(label(new Date(2026, 11, 15, 9, 59))).toBe('Stopped at the Claude limit. Goes on in a moment.');
});

test('the Claude limit holds queued tasks on the Claude plan until its last reset, and no others', () => {
    const stopped = (until: number, whole_plan = true) => agent({ limit_wait: { until, whole_plan } });
    const on = (provider: string) => agent({ status: 'queued', choice: { provider, model: 'm' } });
    const agents = [stopped(200), stopped(300), agent()];
    expect(logic.heldByLimitUntil(on('claude_code'), agents, '', 100)).toBe(300);
    expect(logic.heldByLimitUntil(agent({ choice: null }), agents, 'claude_code', 100)).toBe(300);
    expect(logic.heldByLimitUntil(agent({ choice: null }), agents, 'openai', 100)).toBeNull();
    expect(logic.heldByLimitUntil(on('openai'), agents, '', 100)).toBeNull();
    expect(logic.heldByLimitUntil(on('claude_code'), agents, '', 300), 'reset').toBeNull();
    expect(logic.heldByLimitUntil(on('claude_code'), [stopped(300, false)], '', 100), 'one model’s own limit').toBeNull();
    const elsewhere = agent({ choice: null, claude_account: 'work' });
    expect(logic.heldByLimitUntil(elsewhere, agents, '', 100), 'another account has its own limit').toBeNull();
});

test('knows which agents need attention', () => {
    expect(logic.needsAttention(agent({ status: 'needs_you', unseen: false }))).toBe(true);
    expect(logic.needsAttention(agent({ status: 'idle', unseen: true }))).toBe(true);
    expect(logic.needsAttention(agent({ status: 'failed', unseen: true }))).toBe(true);
    expect(logic.needsAttention(agent({ status: 'working', unseen: true }))).toBe(false);
    expect(logic.needsAttention(agent({ status: 'idle', unseen: false }))).toBe(false);
});

test('opens on an agent asking for permission before one that finished', () => {
    const agents = [
        agent({ id: 'done-late', status: 'idle', unseen: true, updated_at: '2026-12-15T12:00:00+01:00' }),
        agent({ id: 'asking', status: 'needs_you', unseen: true, updated_at: '2026-12-15T09:00:00+01:00' }),
        agent({ id: 'busy', status: 'working', unseen: false, updated_at: '2026-12-15T13:00:00+01:00' }),
    ];
    expect(logic.firstNeedingAttention(agents)?.id).toBe('asking');
    expect(logic.firstNeedingAttention(agents.filter((candidate) => candidate.id !== 'asking'))?.id).toBe('done-late');
    expect(logic.firstNeedingAttention(agents.slice(2))).toBe(null);
});

test('groups agents under their project, oldest first', () => {
    const projects = [project({ id: 'a' }), project({ id: 'b' })];
    const agents = [
        agent({ id: '2', project_id: 'a', created_at: '2026-12-15T10:00:00+01:00' }),
        agent({ id: '1', project_id: 'a', created_at: '2026-12-15T09:00:00+01:00' }),
        agent({ id: '3', project_id: 'b', created_at: '2026-12-15T11:00:00+01:00' }),
    ];
    const groups = logic.groupAgents(projects, agents);
    expect(groups.map((group) => group.agents.map((member) => member.id))).toStrictEqual([['1', '2'], ['3']]);
});

test('totals a diff', () => {
    const totals = logic.diffTotals([fileDiff({ additions: 3, deletions: 1 }), fileDiff({ additions: 2, deletions: 0 })]);
    expect(totals).toStrictEqual({ files: 2, additions: 5, deletions: 1 });
});

test('only lets finished agents with a worktree be merged', () => {
    expect(logic.canFinish(agent({ status: 'idle', base_commit: 'abc' }))).toBe(true);
    expect(logic.canFinish(agent({ status: 'failed', base_commit: 'abc' }))).toBe(true);
    expect(logic.canFinish(agent({ status: 'working', base_commit: 'abc' }))).toBe(false);
    expect(logic.canFinish(agent({ status: 'needs_you', base_commit: 'abc' }))).toBe(false);
    expect(logic.canFinish(agent({ status: 'failed', base_commit: '' }))).toBe(false);
});

test('a review is running while a reviewer of the agent is set up, at work, queued or asking', () => {
    const author = agent({ id: 'author', status: 'idle', base_commit: 'abc' });
    const reviewer = (fields: Parameters<typeof agent>[0]) => agent({ id: 'r', role: 'reviewer', parent_id: 'author', base_commit: 'abc', ...fields });
    for (const status of ['preparing', 'working', 'queued', 'needs_you'] as AgentStatus[]) {
        expect(logic.isBeingReviewed(author, [author, reviewer({ status })]), status).toBe(true);
    }
    for (const status of ['idle', 'failed'] as AgentStatus[]) {
        expect(logic.isBeingReviewed(author, [author, reviewer({ status })]), status).toBe(false);
    }
    expect(logic.isBeingReviewed(author, [author, reviewer({ status: 'working', archived: { at: '2026-12-20T10:00:00+01:00', work: null } })]), 'archived').toBe(false);
    expect(logic.isBeingReviewed(author, [author, reviewer({ status: 'idle', limit_wait: { until: 1, whole_plan: true } })]), 'stopped at the limit').toBe(true);
    expect(logic.isBeingReviewed(author, [author]), 'discarded: gone from the list').toBe(false);
    expect(logic.isBeingReviewed(author, [author, reviewer({ status: 'working', parent_id: 'other' })]), 'another agent’s reviewer').toBe(false);
    expect(logic.isBeingReviewed(author, [author, agent({ role: 'worker', parent_id: 'author', status: 'working' })]), 'a worker').toBe(false);
});

test('review changes waits for the agent to finish and for its running review to end', () => {
    const author = agent({ id: 'author', status: 'idle', base_commit: 'abc' });
    const running = agent({ id: 'r', role: 'reviewer', parent_id: 'author', status: 'working', base_commit: 'abc' });
    expect(logic.canReview(author, [author])).toBe(true);
    expect(logic.canReview(author, [author, running])).toBe(false);
    expect(logic.canReview(author, [author, { ...running, status: 'idle' }]), 'a later round once it is done').toBe(true);
    expect(logic.canReview({ ...author, status: 'working' }, [author])).toBe(false);
    expect(logic.canReview({ ...running, status: 'idle' }, [author, running]), 'a reviewer isn’t reviewed').toBe(false);
});

test('tells a worktree being set up from one an agent that only reads does not have yet', () => {
    expect(logic.worktreeState(agent({ base_commit: 'abc' }))).toBe('ready');
    expect(logic.worktreeState(agent({ base_commit: '' }))).toBe('preparing');
    expect(logic.worktreeState(agent({ base_commit: '', looking: true }))).toBe('looking');
});

test('shows changes only once there is a worktree and its diff has loaded', () => {
    const ready = agent({ base_commit: 'abc' });
    expect(logic.changesView(agent({ looking: true }), null, null)).toBe('looking');
    expect(logic.changesView(agent(), null, null)).toBe('preparing');
    expect(logic.changesView(ready, null, null)).toBe('loading');
    expect(logic.changesView(ready, null, 'git failed')).toBe('error');
    expect(logic.changesView(ready, [], null)).toBe('empty');
    expect(logic.changesView(ready, [fileDiff()], null)).toBe('files');
});

test('the diff loads again after a call that may have changed files, once it has finished', () => {
    const tool = (name: string, output: string | null) => ({ kind: 'tool' as const, id: 't', name, summary: '', input: {}, output, is_error: false });
    expect(logic.mayChangeFiles(tool('Edit', 'ok'))).toBe(true);
    expect(logic.mayChangeFiles(tool('mcp__vixen__Bash', 'ok'))).toBe(true);
    expect(logic.mayChangeFiles(tool('Edit', null))).toBe(false);
    expect(logic.mayChangeFiles(tool('Read', 'text'))).toBe(false);
    expect(logic.mayChangeFiles({ kind: 'notice', text: 'x', is_error: false })).toBe(false);
});

test('a task that only reads shows no branch in the list, since it has none yet', () => {
    expect(logic.branchLine(agent({ base_commit: '', looking: true, branch: 'vixen/what-does-it-do' }))).toBe('No branch yet');
    expect(logic.branchLine(agent({ base_commit: 'abc', branch: 'vixen/fix-cart' }))).toBe('vixen/fix-cart');
});

test('an agent on the default model names it once', () => {
    expect(logic.defaultModelLabel('Claude Code default')).toBe('Claude Code default');
    expect(logic.defaultModelLabel('Sonnet · OpenRouter')).toBe('Sonnet · OpenRouter (default)');
    expect(logic.defaultModelLabel(null)).toBe('Claude Code default');
});

test('applies transcript entries by index without mutating', () => {
    const user: Entry = { kind: 'user', text: 'Fix it' };
    const reply: Entry = { kind: 'assistant', text: 'On it' };
    const notice: Entry = { kind: 'notice', text: 'Stopped', is_error: false };
    const entries = [user];
    const appended = logic.applyEntry(entries, 1, reply);
    const replaced = logic.applyEntry(appended, 0, notice);
    expect(entries).toStrictEqual([user]);
    expect(replaced).toStrictEqual([notice, reply]);
});

test('upserts items by id', () => {
    const list = [{ id: 'a', n: 1 }];
    expect(logic.upsertById(list, { id: 'a', n: 2 })).toStrictEqual([{ id: 'a', n: 2 }]);
    expect(logic.upsertById(list, { id: 'b', n: 3 })).toStrictEqual([
        { id: 'a', n: 1 },
        { id: 'b', n: 3 },
    ]);
});

test('describes tool input: a command as is, anything else as json', () => {
    const nothing = { note: '', command: '', changes: [], fields: [] };
    expect(logic.toolInput({ command: 'ls -la', description: 'List the files', timeout: 5000 })).toEqual({
        ...nothing,
        command: 'ls -la',
        note: 'List the files',
        fields: [{ name: 'Timeout', value: '5000' }],
    });
    expect(logic.toolInput({ command: 'ls -la' }, 'ls -la'), 'the row above says it already').toEqual(nothing);
    expect(logic.toolInput({ file_path: '/w/a.ts', offset: 3 }, 'a.ts').fields).toEqual([{ name: 'Offset', value: '3' }]);
    expect(logic.toolInput({ file_path: '/w/a.ts' }).fields, 'a permission card names the whole path').toEqual([{ name: 'File path', value: '/w/a.ts' }]);
    expect(logic.toolInput(null)).toEqual(nothing);
    expect(logic.toolInput(['a']).fields).toEqual([{ name: 'Input', value: '[\n  "a"\n]' }]);
});

test('a tool that changes a file shows the lines it changes', () => {
    const lines = (input: Parameters<typeof logic.toolInput>[0]) =>
        logic.toolInput(input, 'a.ts').changes.map(({ kind, text }) => `${{ added: '+', removed: '-', context: ' ' }[kind]}${text}`);
    expect(lines({ file_path: '/w/a.ts', old_string: 'one\ntwo\nthree', new_string: 'one\n2\nthree' })).toEqual([' one', '-two', '+2', ' three']);
    expect(lines({ file_path: '/w/a.ts', old_string: 'x\nx', new_string: 'x' }), 'a line counts once').toEqual([' x', '-x']);
    expect(lines({ file_path: '/w/a.ts', old_string: '', new_string: 'new' })).toEqual(['+new']);
    expect(lines({ file_path: '/w/a.ts', content: 'a\n\nb\n' })).toEqual(['+a', '+', '+b']);
    expect(lines({ file_path: '/w/a.ts', diff: '@@ -1 +1 @@\n-old\n+new\n same' })).toEqual([' @@ -1 +1 @@', '-old', '+new', ' same']);
    expect(logic.toolInput({ content: 'no file' }).fields, 'content that is no file').toEqual([{ name: 'Content', value: 'no file' }]);
});

test('collapses consecutive tool calls into one block', () => {
    const entries: Entry[] = [
        { kind: 'user', text: 'Look around' },
        tool('Read'),
        tool('Edit'),
        tool('Read'),
        { kind: 'assistant', text: 'Now the tests' },
        tool('Bash'),
        permission(),
        tool('Bash'),
    ];
    expect(logic.groupEntries(entries)).toStrictEqual([
        { kind: 'entry', index: 0 },
        { kind: 'tools', indices: [1, 2, 3] },
        { kind: 'entry', index: 4 },
        { kind: 'tools', indices: [5] },
        { kind: 'entry', index: 6 },
        { kind: 'tools', indices: [7] },
    ]);
    expect(logic.toolNames(entries, [1, 2, 3])).toBe('Read, Edit');
});

test('hiding tool calls keeps the failed ones when asked, and every picture kept to compare', () => {
    const failed: Entry = { kind: 'tool', id: 'b', name: 'Bash', summary: 'npm test', input: {}, output: 'Failed', is_error: true };
    const before: Entry = { ...failed, id: 's', name: 'browser_screenshot', is_error: false, image: '/before.png', compared: { side: 'before', page: 'Cart' } };
    const entries: Entry[] = [tool('Read'), thought('Hm.'), failed, tool('browser_screenshot', '/look.png'), before];
    const all = [0, 1, 2, 3, 4];
    expect(logic.shownCalls(entries, all, 'all')).toEqual(all);
    expect(logic.shownCalls(entries, all, 'hide_successful'), 'a call still running hasn’t failed').toEqual([2]);
    expect(logic.shownCalls(entries, all, 'hide_all')).toEqual([]);
    expect(logic.toolImages(entries, all)).toEqual(['/look.png', '/before.png']);
    expect(logic.toolImages(entries, all, 'hide_successful')).toEqual(['/before.png']);
    expect(logic.toolImages(entries, all, 'hide_all')).toEqual(['/before.png']);
});

test('an entry is found in its own block, or in its group of tool calls', () => {
    const entries: Entry[] = [{ kind: 'user', text: 'Look around' }, tool('Read'), tool('Edit'), { kind: 'assistant', text: 'Done' }];
    expect(logic.blockOf(entries, 0)).toStrictEqual({ position: 0, group: null });
    expect(logic.blockOf(entries, 2)).toStrictEqual({ position: 1, group: 1 });
    expect(logic.blockOf(entries, 3)).toStrictEqual({ position: 2, group: null });
    expect(logic.blockOf(entries, 9)).toBeNull();
});

test('thoughts among tool calls join their block, and a thought among messages stands alone', () => {
    const entries: Entry[] = [
        { kind: 'user', text: 'Fix it' },
        thought('Where is it?'),
        tool('Read'),
        thought(),
        tool('Edit'),
        thought('Done.'),
        { kind: 'assistant', text: 'Fixed.' },
        thought('Anything else?'),
        { kind: 'assistant', text: 'No.' },
    ];
    expect(logic.groupEntries(entries)).toStrictEqual([
        { kind: 'entry', index: 0 },
        { kind: 'tools', indices: [1, 2, 3, 4, 5] },
        { kind: 'entry', index: 6 },
        { kind: 'entry', index: 7 },
        { kind: 'entry', index: 8 },
    ]);
    expect(logic.toolNames(entries, [1, 2, 3, 4, 5])).toBe('Read, Edit');
});

test('a working agent is thinking before its first word and after each tool result', () => {
    const asked: Entry[] = [{ kind: 'user', text: 'Fix it' }];
    expect(logic.activity(asked, 'working')).toStrictEqual({ key: 'thinking:1', kind: 'thinking', verb: 'Thinking', detail: '' });
    // The thought that then appears keeps the step, so its time goes on.
    expect(logic.activity([...asked, thought('', { live: true })], 'working')?.key).toBe('thinking:1');
    expect(logic.activity([...asked, thought('Hmm', { duration_ms: 4000 })], 'working')?.kind).toBe('thinking');
    expect(logic.activityText(logic.activity([...asked, call('Bash', 'ls', 'a.txt')], 'working')!)).toBe('Thinking…');
});

test('a working agent says when its chat is being summarized', () => {
    const entries: Entry[] = [{ kind: 'user', text: 'Go' }, call('Bash', 'ls', 'a.txt')];
    expect(logic.activityText(logic.activity(entries, 'working', true)!)).toBe('Summarizing the chat to make room…');
    expect(logic.activity(entries, 'needs_you', true)?.kind, 'a question for the user comes first').toBe('waiting');
    expect(logic.activity(entries, 'idle', true)).toBeNull();
});

test('a working agent is writing while its reply grows', () => {
    const entries: Entry[] = [{ kind: 'user', text: 'Hi' }, thought('', { duration_ms: 2000 }), { kind: 'assistant', text: 'Hello th' }];
    expect(logic.activity(entries, 'working')).toStrictEqual({ key: 'writing:2', kind: 'writing', verb: 'Writing', detail: '' });
    expect(logic.activityText(logic.activity(entries, 'working')!)).toBe('Writing…');
    // A reply emptied by a retried request isn't written yet.
    expect(
        logic.activity(
            [
                { kind: 'user', text: 'Hi' },
                { kind: 'assistant', text: '' },
            ],
            'working',
        )?.kind,
    ).toBe('thinking');
});

test('a tool call without a result says what it is doing with its summary', () => {
    const doing = (name: string, summary: string) => logic.activityText(logic.activity([{ kind: 'user', text: 'Go' }, call(name, summary)], 'working')!);
    expect(doing('Bash', 'npm test')).toBe('Running npm test…');
    expect(doing('Check', 'npm run check'), 'the project’s check after a turn').toBe('Checking with npm run check…');
    expect(doing('Read', 'src/app.ts')).toBe('Reading src/app.ts…');
    expect(doing('Edit', 'ui/agents.ts')).toBe('Editing ui/agents.ts…');
    expect(doing('mcp__vixen__Write', 'notes.md')).toBe('Writing notes.md…');
    expect(doing('Grep', 'Outbox in app')).toBe('Searching for Outbox in app…');
    expect(doing('WebSearch', 'tauri events')).toBe('Searching the web for tauri events…');
    expect(doing('github_read', '#12')).toBe('Reading on GitHub: #12…');
    expect(doing('github_search', 'login is:open')).toBe('Searching GitHub for login is:open…');
    expect(doing('skills_search', '“release notes”')).toBe('Looking up skills “release notes”…');
    expect(doing('mcp__vixen__skills_read', 'fix: scripts/run.sh')).toBe('Reading the skill fix: scripts/run.sh…');
    expect(doing('browser_open', 'http://127.0.0.1:8001/register')).toBe('Browsing http://127.0.0.1:8001/register…');
    expect(doing('browser_click', 'Sign up button')).toBe('Clicking Sign up button…');
    expect(doing('browser_hover', 'Products menu')).toBe('Hovering over Products menu…');
    expect(doing('browser_upload', 'cat.png into photo field')).toBe('Uploading cat.png into photo field…');
    expect(doing('browser_accessibility', 'browser_accessibility')).toBe('Checking accessibility…');
    expect(doing('browser_size', 'phone')).toBe('Resizing the page to phone…');
    expect(doing('browser_snapshot', 'browser_snapshot')).toBe('Reading the page…');
    expect(doing('TodoWrite', 'Updated the task list')).toBe('Updating the task list…');
    expect(doing('mail_wait', 'mail_wait')).toBe('Using mail_wait…');
    expect(logic.activity([call('Bash', 'npm test')], 'working')?.key).toBe('tool:0');
});

test('of calls made together, the newest one still running is shown, past the thoughts after it', () => {
    const entries: Entry[] = [{ kind: 'user', text: 'Go' }, call('Read', 'a.ts'), call('Read', 'b.ts', 'done'), thought('', { live: true })];
    expect(logic.activityText(logic.activity(entries, 'working')!)).toBe('Reading a.ts…');
});

test('a long command is cut to one short line ending in one ellipsis', () => {
    const command = `npm run build && ${'x'.repeat(100)}`;
    const text = logic.activityText(logic.activity([call('Bash', command)], 'working')!);
    expect(text.startsWith('Running npm run build && xxx')).toBeTruthy();
    expect(text.endsWith('x…')).toBeTruthy();
    expect(text.length).toBeLessThanOrEqual('Running '.length + 60);
    expect(text.match(/…/g)?.length).toBe(1);
});

test('an agent waiting for approval says so, and one that is not running does nothing', () => {
    expect(logic.activityText(logic.activity([permission()], 'needs_you')!)).toBe('Waiting for your approval above');
    expect(logic.activity([call('Bash', 'ls')], 'idle')).toBeNull();
    expect(logic.activity([], 'failed')).toBeNull();
});

test('a quick tool call never flashes in the status line, and a long one shows once it has lasted', () => {
    const thinking = (index: number): Activity => ({ key: `thinking:${index}`, kind: 'thinking', verb: 'Thinking', detail: '' });
    const reading: Activity = { key: 'tool:2', kind: 'tool', verb: 'Reading', detail: 'a.ts' };
    const testing: Activity = { key: 'tool:4', kind: 'tool', verb: 'Running', detail: 'npm test' };
    const first = logic.steadyActivity(undefined, thinking(1), 1000);
    expect(first).toStrictEqual({ activity: thinking(1), since: 1000, next: null });

    // Read answers within 40ms: the line keeps saying it thinks, and keeps counting from 1000.
    const quick = logic.steadyActivity(first, reading, 5000);
    expect(quick.activity).toStrictEqual(thinking(1));
    expect(quick.next).toStrictEqual({ activity: reading, since: 5000 });
    const after = logic.steadyActivity(quick, thinking(3), 5040);
    expect([after.activity, after.since, after.next]).toStrictEqual([thinking(3), 1000, null]);

    // npm test goes on: it shows once it has lasted, counted from when it began.
    const started = logic.steadyActivity(after, testing, 6000);
    expect(started.activity.key).toBe('thinking:3');
    expect(logic.steadyActivity(started, testing, 6000 + logic.STEADY_MS - 1).activity.key).toBe('thinking:3');
    expect(logic.steadyActivity(started, testing, 6000 + logic.STEADY_MS)).toStrictEqual({ activity: testing, since: 6000, next: null });

    // Waiting for the user shows at once.
    const waiting: Activity = { key: 'waiting', kind: 'waiting', verb: 'Waiting for your approval above', detail: '' };
    expect(logic.steadyActivity(after, waiting, 7000).activity).toStrictEqual(waiting);
});

test('a thought that ended reads as the time it took', () => {
    expect(logic.thoughtLabel({ kind: 'thinking', text: '', duration_ms: 12_400, live: false })).toBe('Thought for 12s');
    expect(logic.thoughtLabel({ kind: 'thinking', text: '', duration_ms: 200, live: false })).toBe('Thought for 1s');
    expect(logic.thoughtLabel({ kind: 'thinking', text: 'Hmm', duration_ms: 0, live: false })).toBe('Thought');
});

test('browser tools read as actions and their screenshots are collected', () => {
    const entries: Entry[] = [tool('browser_open'), tool('browser_click'), tool('browser_screenshot', '/data/attachments/a1/screenshot-1.jpg'), tool('Bash')];
    expect(logic.toolNames(entries, [0, 1, 2, 3])).toBe('Open page, Click, Screenshot, Bash');
    expect(logic.toolLabel('browser_type')).toBe('Type');
    expect(logic.toolLabel('skills_read')).toBe('Read skill');
    expect(logic.toolLabel('mail_wait')).toBe('mail_wait');
    expect(logic.toolImages(entries, [0, 1, 2, 3])).toStrictEqual(['/data/attachments/a1/screenshot-1.jpg']);
});

test('sorts agents into sidebar sections, newest first', () => {
    const at = (id: string, status: AgentStatus, unseen: boolean, minute: string) => agent({ id, status, unseen, updated_at: `2026-12-15T10:${minute}:00+01:00` });
    const sections = logic.sectionAgents([
        at('asking', 'needs_you', true, '01'),
        at('crashed', 'failed', true, '02'),
        at('old-failure', 'failed', false, '03'),
        at('busy', 'working', false, '04'),
        at('setting-up', 'preparing', false, '05'),
        at('done', 'idle', true, '06'),
        at('seen', 'idle', false, '07'),
    ]);
    const ids = (list: { id: string }[]) => list.map((item) => item.id);
    expect(ids(sections.attention)).toStrictEqual(['crashed', 'asking']);
    expect(ids(sections.working)).toStrictEqual(['setting-up', 'busy']);
    expect(ids(sections.ready)).toStrictEqual(['done']);
    expect(ids(sections.settled)).toStrictEqual(['seen', 'old-failure']);
});

test('filters agents on title, branch and project with every word', () => {
    const projects = [project({ id: 'p1', name: 'allinmotion' }), project({ id: 'p2', name: 'vixen' })];
    const agents = [
        agent({ id: '1', project_id: 'p1', title: 'Fix mail filter', branch: 'vixen/fix-mail-filter' }),
        agent({ id: '2', project_id: 'p2', title: 'Dark mode', branch: 'vixen/dark-mode' }),
    ];
    const ids = (query: string) => logic.filterAgents(agents, projects, query).map((found) => found.id);
    expect(ids('')).toStrictEqual(['1', '2']);
    expect(ids('mail')).toStrictEqual(['1']);
    expect(ids('ALLINMOTION filter')).toStrictEqual(['1']);
    expect(ids('dark-mode')).toStrictEqual(['2']);
    expect(ids('mail dark')).toStrictEqual([]);
});

test('gives each project a stable two-letter badge', () => {
    expect(logic.projectBadge('allinmotion').letters).toBe('AL');
    expect(logic.projectBadge('demo-project').letters).toBe('DP');
    expect(logic.projectBadge('t3 code').letters).toBe('TC');
    expect(logic.projectBadge('vixen')).toStrictEqual(logic.projectBadge('vixen'));
    expect(logic.projectBadge('vixen').color).toMatch(/^#[0-9a-f]{6}$/);
});

test('agents started by another agent are listed under it, in its most urgent section', () => {
    const at = (minute: number) => `2026-12-15T10:${String(minute).padStart(2, '0')}:00`;
    const agents = [
        agent({ id: 'lead', role: 'lead', status: 'idle', unseen: false, created_at: at(0), updated_at: at(1) }),
        agent({ id: 'w2', role: 'worker', parent_id: 'lead', status: 'idle', unseen: false, created_at: at(3), updated_at: at(3) }),
        agent({ id: 'w1', role: 'worker', parent_id: 'lead', status: 'needs_you', unseen: true, created_at: at(2), updated_at: at(2) }),
        agent({ id: 'solo', role: 'solo', status: 'idle', unseen: false, created_at: at(4), updated_at: at(9) }),
        agent({ id: 'orphan', role: 'reviewer', parent_id: 'gone', status: 'working', unseen: false, created_at: at(5), updated_at: at(5) }),
    ];
    const sections = logic.sectionFamilies(agents);
    expect(sections.attention.map((family) => family.agent.id)).toStrictEqual(['lead']);
    expect(
        sections.attention[0]?.children.map((child) => child.id),
        'oldest first',
    ).toStrictEqual(['w1', 'w2']);
    expect(sections.working.map((family) => family.agent.id)).toStrictEqual(['orphan']);
    expect(sections.settled.map((family) => family.agent.id)).toStrictEqual(['solo']);
    expect(logic.roleLabel(agents[0])).toBe('Lead');
    expect(logic.roleLabel(agents[3])).toBe('');
});

test("a worker's reviewer is listed in its lead's family, and keeps the family in sight when selected", () => {
    const at = (minute: number) => `2026-12-15T10:${String(minute).padStart(2, '0')}:00`;
    const agents = [
        agent({ id: 'lead', role: 'lead', status: 'idle', unseen: false, created_at: at(0), updated_at: at(1) }),
        agent({ id: 'worker', role: 'worker', parent_id: 'lead', status: 'idle', unseen: false, created_at: at(2), updated_at: at(2) }),
        agent({ id: 'reviewer', role: 'reviewer', parent_id: 'worker', status: 'idle', unseen: false, created_at: at(3), updated_at: at(3) }),
    ];
    const sections = logic.sectionFamilies(agents);
    expect(sections.settled.map((family) => family.agent.id)).toStrictEqual(['lead']);
    expect(sections.settled[0]?.children.map((child) => child.id)).toStrictEqual(['worker', 'reviewer']);

    const layout = logic.sidebarLayout(sections, false, 'reviewer', { working: true, settled: false });
    expect(
        layout.top.map((family) => family.agent.id),
        'the reviewer brings its family out of the closed group',
    ).toStrictEqual(['lead']);
});

test('agents changing the same files are warned about, reviewers aside', () => {
    const mine = agent({ id: 'a', project_id: 'p', worktree: '/w/a', changed_files: ['src/app.js', 'README.md'], base_files: ['README.md', 'other.txt'] });
    const agents = [
        mine,
        agent({ id: 'b', project_id: 'p', worktree: '/w/b', changed_files: ['src/app.js', 'x.js'] }),
        agent({ id: 'c', project_id: 'p', worktree: '/w/c', changed_files: ['y.js'] }),
        agent({ id: 'r', project_id: 'p', worktree: '/w/a', role: 'reviewer', changed_files: ['src/app.js'] }),
        agent({ id: 'd', project_id: 'q', worktree: '/w/d', changed_files: ['src/app.js'] }),
    ];
    const found = logic.overlaps(mine, agents);
    expect(found.map((overlap) => [overlap.agent.id, overlap.files])).toStrictEqual([['b', ['src/app.js']]]);
    expect(logic.baseClashes(mine)).toStrictEqual(['README.md']);
    expect(logic.fileList(['a/b/one.rs', 'two.rs', 'three.rs', 'four.rs', 'five.rs'])).toBe('one.rs, two.rs, three.rs and 2 more');
});

test('once Vixen merged the work in memory, only files that really conflict are warned about', () => {
    const mine = agent({
        id: 'a',
        project_id: 'p',
        worktree: '/w/a',
        changed_files: ['mod.rs', 'tests.rs'],
        base_files: ['mod.rs'],
        base_conflicts: [],
        conflicts: { b: [], c: ['tests.rs'] },
    });
    const agents = [
        mine,
        agent({ id: 'b', project_id: 'p', worktree: '/w/b', changed_files: ['mod.rs'] }),
        agent({ id: 'c', project_id: 'p', worktree: '/w/c', changed_files: ['mod.rs', 'tests.rs'] }),
        agent({ id: 'd', project_id: 'p', worktree: '/w/d', changed_files: ['tests.rs'] }),
    ];
    expect(
        logic.overlaps(mine, agents).map((overlap) => [overlap.agent.id, overlap.files]),
        'b merges cleanly; d is not merged yet, so the shared file counts',
    ).toStrictEqual([
        ['c', ['tests.rs']],
        ['d', ['tests.rs']],
    ]);
    expect(logic.baseClashes(mine), 'main changed mod.rs elsewhere in the file').toStrictEqual([]);
    expect(logic.baseClashes({ ...mine, base_conflicts: ['mod.rs'] })).toStrictEqual(['mod.rs']);
});

test('an agent takes in the remote branch once the local base branch lags behind it', () => {
    expect(logic.newestBase(agent({ base_branch: 'main' }))).toBe('main');
    expect(logic.newestBase(agent({ base_branch: 'main', newest_base: 'origin/main' }))).toBe('origin/main');
});

test('queued tasks get a section of their own, oldest first, and only open tasks can be followed', () => {
    const agents = [
        agent({ id: 'q2', status: 'queued', created_at: '2026-12-15T10:02', updated_at: '2026-12-15T10:09', project_id: 'p' }),
        agent({ id: 'q1', status: 'queued', created_at: '2026-12-15T10:01', updated_at: '2026-12-15T10:01', project_id: 'p' }),
        agent({ id: 'w', status: 'working', created_at: '2026-12-15T10:00', updated_at: '2026-12-15T10:00', project_id: 'p' }),
        agent({ id: 'child', parent_id: 'w', role: 'worker', status: 'idle', created_at: '2026-12-15T10:03', updated_at: '2026-12-15T10:03', project_id: 'p' }),
        agent({ id: 'elsewhere', status: 'idle', created_at: '2026-12-15T10:04', updated_at: '2026-12-15T10:04', project_id: 'other' }),
    ];
    expect(logic.sectionFamilies(agents).queued.map((family) => family.agent.id)).toStrictEqual(['q1', 'q2']);
    expect(logic.followable(agents, 'p').map((open) => open.id)).toStrictEqual(['q2', 'q1', 'w']);
    const stopped = agent({ id: 'stopped', status: 'idle', limit_wait: { until: 1, whole_plan: true }, created_at: '2026-12-15T10:00' });
    expect(
        logic.sectionFamilies([...agents, stopped]).queued.map((family) => family.agent.id),
        'one the Claude limit stopped waits with them',
    ).toStrictEqual(['stopped', 'q1', 'q2']);
});

test('the sidebar puts tasks to look at on top and working and settled ones in groups below', () => {
    const family = (id: string): Family => ({ agent: agent({ id }), children: [] });
    const sections: Sections = {
        attention: [family('asks')],
        working: [family('busy')],
        queued: [family('waits')],
        ready: [family('done')],
        settled: [family('old')],
        held: [family('aside')],
    };
    const ids = (list: Family[]) => list.map((item) => item.agent.id);

    const layout = logic.sidebarLayout(sections, false);
    expect(ids(layout.top)).toStrictEqual(['asks', 'done', 'waits']);
    expect(ids(layout.working)).toStrictEqual(['busy']);
    expect(ids(layout.settled)).toStrictEqual(['old']);
    expect(ids(layout.held)).toStrictEqual(['aside']);

    const searched = logic.sidebarLayout(sections, true);
    expect(ids(searched.top), 'a search shows every match in one list').toStrictEqual(['asks', 'busy', 'waits', 'done', 'old', 'aside']);
    expect(searched.working.length + searched.settled.length + searched.held.length).toBe(0);
});

test('pinned tasks come first and are listed once, whatever they are doing', () => {
    const family = (id: string, pinned = false, created_at = '2026-12-15T09:00'): Family => ({ agent: agent({ id, pinned, created_at }), children: [] });
    const sections: Sections = {
        attention: [family('asks')],
        working: [family('busy'), family('pinned-busy', true, '2026-12-15T10:00')],
        queued: [],
        ready: [],
        settled: [family('pinned-old', true, '2026-12-15T08:00'), family('old')],
        held: [family('pinned-aside', true)],
    };
    const ids = (list: Family[]) => list.map((item) => item.agent.id);
    const layout = logic.sidebarLayout(sections, false, 'pinned-old');
    expect(ids(layout.top)).toStrictEqual(['pinned-busy', 'pinned-old', 'asks']);
    expect(ids(layout.held), 'on hold comes before pinned').toStrictEqual(['pinned-aside']);
    expect(ids(layout.working)).toStrictEqual(['busy']);
    expect(ids(layout.settled)).toStrictEqual(['old']);
});

test('the selected task stays in sight instead of hiding in a closed group', () => {
    const family = (id: string, children: string[] = []): Family => ({ agent: agent({ id }), children: children.map((child) => agent({ id: child })) });
    const sections: Sections = { attention: [], working: [family('busy')], queued: [], ready: [], settled: [family('lead', ['worker']), family('old')], held: [] };
    const ids = (list: Family[]) => list.map((item) => item.agent.id);

    const closed = logic.sidebarLayout(sections, false, 'worker', { working: true, settled: false });
    expect(ids(closed.top), "a worker brings its lead's family along").toStrictEqual(['lead']);
    expect(ids(closed.settled)).toStrictEqual(['old']);

    const opened = logic.sidebarLayout(sections, false, 'lead', { working: true, settled: true });
    expect(ids(opened.top), 'in an open group it stays where it was clicked').toStrictEqual([]);
    expect(ids(opened.settled)).toStrictEqual(['lead', 'old']);
});

test('files can be restored to before a message with a snapshot, between turns', () => {
    const idle = agent({
        status: 'idle',
        checkpoints: [
            { entry: 0, commit: 'a' },
            { entry: 4, commit: 'b' },
        ],
    });
    expect(logic.canRestore(idle, 4)).toBe(true);
    expect(logic.canRestore(idle, 2), 'no snapshot for that message').toBe(false);
    expect(logic.canRestore({ ...idle, status: 'working' }, 4), 'not while it works').toBe(false);
    expect(logic.canRestore(agent({ status: 'idle' }), 0), 'an agent saved before checkpoints has none').toBe(false);
    expect(logic.canRestore({ ...idle, archived: { at: '2026-12-20T10:00:00+01:00', work: null } }, 4), 'an archived task has no worktree').toBe(false);
});

test('only the reply that ends a turn can be rated, once the turn is over', () => {
    const entries: Entry[] = [
        { kind: 'user', text: 'Fix it' },
        { kind: 'assistant', text: 'Looking first.' },
        { kind: 'thinking', text: '', duration_ms: 1, live: false },
        { kind: 'assistant', text: 'Fixed.' },
    ];
    expect(logic.endsTurn(entries, 3, 'idle')).toBe(true);
    expect(logic.endsTurn(entries, 3, 'working'), 'more may come').toBe(false);
    expect(logic.endsTurn(entries, 1, 'idle'), 'words on the way').toBe(false);
    expect(logic.endsTurn(entries, 0, 'idle')).toBe(false);
    expect(logic.endsTurn([...entries, { kind: 'user', text: 'Next' }], 3, 'working'), 'an earlier turn stays rateable').toBe(true);
    const rated = agent({ ratings: [{ entry: 3, good: false }] });
    expect([logic.ratingOf(rated, 3), logic.ratingOf(rated, 1)]).toEqual([false, null]);
});

test('only the last reply to the user can be redone, between turns, with a snapshot or without files', () => {
    const entries: Entry[] = [
        { kind: 'user', text: 'Fix it' },
        { kind: 'assistant', text: 'Fixed.' },
        { kind: 'user', text: 'Now the tests' },
        { kind: 'user', text: 'All of them' },
        { kind: 'assistant', text: 'Tested.' },
    ];
    const idle = agent({ checkpoints: [0, 2].map((entry) => ({ entry, commit: 'a' })) });
    expect(logic.redoOf(idle, entries, 4)).toEqual({ restores: true });
    expect(logic.redoOf(idle, entries, 1), 'an earlier reply').toBeNull();
    expect(logic.redoOf({ ...idle, status: 'working' }, entries, 4)).toBeNull();
    expect(logic.redoOf({ ...idle, role: 'reviewer' }, entries, 4), 'its files are the author’s').toBeNull();
    expect(logic.redoOf({ ...idle, archived: { at: '2026-12-20T10:00:00+01:00', work: null } }, entries, 4)).toBeNull();
    expect(logic.redoOf(agent(), entries, 4), 'no snapshot to go back to').toBeNull();
    expect(logic.redoOf(agent({ looking: true }), entries, 4), 'it only read').toEqual({ restores: false });
    const checked: Entry[] = [...entries.slice(0, 2), { kind: 'user', text: '[Check] npm test failed' }, { kind: 'assistant', text: 'Fixed that.' }];
    expect(logic.redoOf(idle, checked, 3), 'Vixen asked for it').toBeNull();
    const followedUp: Entry[] = [...entries.slice(0, 2), { kind: 'user', text: '[Task] From the agent working on “Search”.' }, { kind: 'assistant', text: 'Done.' }];
    expect(logic.redoOf(idle, followedUp, 3), 'another agent asked for it').toBeNull();
});

test('a task can be forked once it has started, and from before any message with a snapshot, even while it works', () => {
    const working = agent({ status: 'working', checkpoints: [{ entry: 0, commit: 'a' }] });
    expect(logic.canFork(working), 'the backend explains why it waits').toBe(true);
    expect(logic.canForkFrom(working, 0)).toBe(true);
    expect(logic.canForkFrom(working, 2), 'no snapshot for that message').toBe(false);
    expect(logic.canFork(agent({ status: 'queued' }))).toBe(false);
    expect(logic.canFork(agent({ status: 'preparing' }))).toBe(false);
    expect(logic.canForkFrom(agent({ role: 'reviewer', checkpoints: [{ entry: 0, commit: 'a' }] }), 0), 'a review has nothing of its own').toBe(false);
    expect(logic.canForkFrom({ ...working, archived: { at: '2026-12-20T10:00:00+01:00', work: null } }, 0), 'not from an archived task').toBe(false);
});

test('a fork from a message starts with that message in its composer', () => {
    const entries: Entry[] = [
        { kind: 'user', text: 'Fix the login' },
        { kind: 'assistant', text: 'Done.' },
        { kind: 'user', text: 'Now the signup' },
    ];
    expect(logic.forkDraft(entries, 2)).toBe('Now the signup');
    expect(logic.forkDraft(entries, 1), 'only a message of the user').toBe('');
    expect(logic.forkDraft(undefined, 0)).toBe('');
});

test('a fork names the task it came from, by its title then once that task is gone', () => {
    const source = agent({ id: 'src', title: 'Fix the login, renamed' });
    const fork = agent({ id: 'f', forked_from: { agent_id: 'src', title: 'Fix the login', entry: 2 } });
    expect(logic.forkSource(fork, [source, fork])).toStrictEqual({ id: 'src', title: 'Fix the login, renamed' });
    expect(logic.forkSource(fork, [fork])).toStrictEqual({ id: null, title: 'Fix the login' });
    expect(logic.forkSource(source, [source])).toBe(null);
});

test('a fork is listed right after the task it came from', () => {
    const at = (id: string, updated: string, from?: string) =>
        agent({ id, updated_at: `2026-12-15T09:0${updated}:00+01:00`, forked_from: from ? { agent_id: from, title: from, entry: null } : null });
    const agents = [at('old', '1'), at('newest', '9'), at('fork', '8', 'old'), at('fork-of-fork', '7', 'fork'), at('orphan', '5', 'gone')];
    expect(logic.sectionFamilies(agents).settled.map((family) => family.agent.id)).toStrictEqual(['newest', 'orphan', 'old', 'fork', 'fork-of-fork']);
});

test('an agent with a spending limit shows what it spent of it, and stops at it', () => {
    expect(logic.budgetState({ cost_usd: 3, budget_usd: null })).toBe(null);
    expect(logic.budgetState({ cost_usd: 1.5, budget_usd: 5 })).toStrictEqual({ spent: 1.5, budget: 5, reached: false, label: '$1.50 of $5.00' });
    expect(logic.budgetState({ cost_usd: 5.02, budget_usd: 5 })?.reached).toBe(true);
});

test('running a task again starts from its first message and its picks', () => {
    const lead = agent({
        project_id: 'p1',
        title: 'Fix login',
        choice: { provider: 'x', model: 'm' },
        effort: 'high',
        permission_mode: 'default',
        base_branch: 'dev',
        role: 'lead',
    });
    const entries: Entry[] = [
        { kind: 'notice', text: 'n', is_error: false },
        { kind: 'user', text: 'Fix the login form' },
        { kind: 'user', text: 'Also the test' },
    ];
    expect(logic.rerunDraft(lead, entries)).toStrictEqual({
        projectId: 'p1',
        text: 'Fix the login form',
        choice: { provider: 'x', model: 'm' },
        effort: 'high',
        permission: 'default',
        base: 'dev',
        lead: true,
    });
    expect(logic.rerunDraft({ ...lead, role: 'solo' }, undefined).text, 'without its transcript, the title').toBe('Fix login');
});

test('the templates menu says what templates are while there are none, and saves only what is typed', () => {
    const none = () => {};
    const empty = logic.templateMenu([], '', none, none);
    expect(empty[0]).toMatchObject({ note: true, label: 'Type a prompt, then save it here to reuse it.' });
    expect(empty.at(-1)).toMatchObject({ label: 'Save this prompt as a template…', disabled: true });
    expect(logic.templateMenu([], 'Fix it', none, none).at(-1)).toMatchObject({ disabled: false });

    const used: string[] = [];
    const menu = logic.templateMenu([{ name: 'Upgrade', text: 'Upgrade the dependencies.' }], '', (template) => used.push(template.name), none);
    expect(menu.map((entry) => (entry === '-' ? '-' : entry.label))).toStrictEqual(['Upgrade', '-', 'Save this prompt as a template…']);
    const [first] = menu;
    if (first && first !== '-' && 'run' in first) void first.run();
    expect(used).toStrictEqual(['Upgrade']);
});

test('a template goes in place of an empty prompt, or after what is typed', () => {
    expect(logic.insertTemplate('  ', 'Add tests.')).toBe('Add tests.');
    expect(logic.insertTemplate('Fix it\n', 'Add tests.')).toBe('Fix it\n\nAdd tests.');
});

test('a task whose pull request was merged or closed offers to be archived until it is', () => {
    const opened = { pull_request: 'https://github.com/acme/app/pull/7', archived: null };
    expect(logic.pullRequestEnding(opened)).toBe(null);
    expect(logic.pullRequestEnding({ ...opened, pull_request_watch: { state: 'OPEN' } })).toBe(null);
    expect(logic.pullRequestEnding({ ...opened, pull_request_watch: { state: 'MERGED' } })).toBe('Its pull request was merged.');
    expect(logic.pullRequestEnding({ ...opened, pull_request_watch: { state: 'CLOSED' } })).toBe('Its pull request was closed without being merged.');
    expect(logic.pullRequestEnding({ ...opened, archived: { at: '2026-12-21T10:00:00+01:00', work: null }, pull_request_watch: { state: 'MERGED' } })).toBe(null);
});

test('comments on the diff go to the agent with their file, line and code', () => {
    const comments: DiffComment[] = [
        { path: 'src/app.rs', line: 12, side: 'new', code: '    let x = 1;', text: 'Use a constant here.' },
        { path: 'old.rs', line: 3, side: 'old', code: '', text: 'Why remove this?' },
    ];
    expect(logic.commentsMessage(comments)).toBe(
        'Comments on your changes:\n\n- `src/app.rs` line 12 (`let x = 1;`): Use a constant here.\n- `old.rs` removed line 3: Why remove this?\n\nWork on each of them, then say what you changed.',
    );
    expect(logic.lineSpot({ kind: 'removed', text: 'gone', old_number: 4, new_number: null })).toStrictEqual({ number: 4, side: 'old' });
    const [first] = comments;
    expect(first && logic.commentOn(first, 'src/app.rs', { number: 12, side: 'new' })).toBe(true);
    expect(first && logic.commentOn(first, 'src/app.rs', { number: 12, side: 'old' })).toBe(false);
});

test('the project menu lists projects with the latest tasks first, then the rest by name', () => {
    const projects = ['zebra', 'apple', 'shop', 'blog'].map((name) => project({ id: name, name, path: `/Users/me/${name}` }));
    const agents = [
        agent({ project_id: 'blog', updated_at: '2026-12-10T10:00:00Z' }),
        agent({ project_id: 'shop', updated_at: '2026-12-16T10:00:00Z' }),
        agent({ project_id: 'blog', updated_at: '2026-12-01T10:00:00Z' }),
    ];
    expect(logic.projectMenu(projects, agents, '').map((found) => found.name)).toEqual(['shop', 'blog', 'apple', 'zebra']);
});

test('the project menu lists No project first, found by its name and not its folder', () => {
    const scratch = project({ id: 'scratch', name: 'No project', path: '/Users/me/Library/vixen/scratch', scratch: true });
    const projects = [project({ id: 'shop', name: 'shop', path: '/Users/me/shop' }), scratch];
    const agents = [agent({ project_id: 'shop', updated_at: '2026-12-16T10:00:00Z' })];
    expect(logic.projectMenu(projects, agents, '').map((found) => found.id)).toEqual(['scratch', 'shop']);
    expect(logic.projectMenu(projects, agents, 'no proj').map((found) => found.id)).toEqual(['scratch']);
    expect(logic.projectMenu(projects, agents, 'library').map((found) => found.id)).toEqual([]);
});

test('a new task is for the project chosen, else the first of the user’s, else No project', () => {
    const scratch = project({ id: 'scratch', name: 'No project', scratch: true });
    const shop = project({ id: 'shop', name: 'shop' });
    expect(logic.newTaskProject([shop, scratch], 'scratch')?.id).toBe('scratch');
    expect(logic.newTaskProject([shop, scratch], null)?.id).toBe('shop');
    expect(logic.newTaskProject([shop, scratch], 'removed')?.id, 'a chosen project that is gone').toBe('shop');
    expect(logic.newTaskProject([scratch], null)?.id, 'only No project: just ask').toBe('scratch');
    expect(logic.newTaskProject([], null)).toBeNull();
    expect(logic.ownProjects([shop, scratch])).toEqual([shop]);
    expect(logic.isScratch(scratch)).toBe(true);
    expect(logic.isScratch(shop)).toBe(false);
});

test('the sidebar lists the user’s projects by name, each with its tasks but not their workers', () => {
    const projects = [
        project({ id: 'zebra', name: 'zebra' }),
        project({ id: 'scratch', name: 'No project', scratch: true }),
        project({ id: 'shop', name: 'Shop' }),
        project({ id: 'apple', name: 'apple' }),
    ];
    const agents = [
        agent({ id: 'a', project_id: 'shop' }),
        agent({ id: 'b', project_id: 'shop' }),
        agent({ id: 'b-worker', project_id: 'shop', parent_id: 'b' }),
        agent({ id: 'c', project_id: 'scratch' }),
    ];
    const rows = logic.sidebarProjects(projects, agents, '');
    expect(
        rows.map((row) => row.project.id),
        'by name, whatever the case, without No project',
    ).toEqual(['apple', 'shop', 'zebra']);
    expect(rows.map((row) => row.tasks)).toEqual([0, 2, 0]);
});

test('the sidebar’s projects are found by every word of the search, in their name only', () => {
    const projects = [project({ id: 'shop', name: 'Web shop', path: '/Users/me/work/shop' }), project({ id: 'blog', name: 'blog', path: '/Users/me/work/blog' })];
    expect(logic.sidebarProjects(projects, [], 'shop WEB').map((row) => row.project.id)).toEqual(['shop']);
    expect(logic.sidebarProjects(projects, [], 'work'), 'not by folder: every project would match').toEqual([]);
});

test('the project menu finds projects by every word typed, in their name or folder', () => {
    const projects = [project({ id: 'a', name: 'shop', path: '/Users/me/work/shop' }), project({ id: 'b', name: 'blog', path: '/Users/me/home/blog' })];
    expect(logic.projectMenu(projects, [], 'SHO').map((found) => found.id)).toEqual(['a']);
    expect(logic.projectMenu(projects, [], 'work shop').map((found) => found.id)).toEqual(['a']);
    expect(logic.projectMenu(projects, [], 'work blog')).toEqual([]);
    expect(logic.matchesWords('main', '  ')).toBe(true);
});

test('a composer menu opens upward, downward when there is more room below, and never past the window', () => {
    expect(logic.menuPlacement({ top: 600, bottom: 630 }, 800, 400)).toEqual({ up: true, maxHeight: 400 });
    expect(logic.menuPlacement({ top: 350, bottom: 380 }, 640, 460), 'too tall: as tall as the room above').toEqual({ up: true, maxHeight: 336 });
    expect(logic.menuPlacement({ top: 120, bottom: 150 }, 800, 400), 'more room below').toEqual({ up: false, maxHeight: 400 });
    expect(logic.menuPlacement({ top: 120, bottom: 150 }, 300, 400), 'below is short too').toEqual({ up: false, maxHeight: 136 });
});

test('the model menu lists one provider’s models, or every provider’s that match what is typed', () => {
    const groups = [
        {
            provider: 'claude_code',
            kind: 'claude_code',
            builtin: true,
            label: 'Claude Code',
            options: [
                { value: 'claude_code|opus', label: 'Opus 5.5', model: 'opus' },
                { value: 'claude_code|haiku', label: 'Haiku 5.5', model: 'haiku' },
            ],
        },
        {
            provider: 'or',
            kind: 'openrouter',
            builtin: false,
            label: 'OpenRouter',
            options: [
                { value: 'or|anthropic/claude-haiku', label: 'Claude Haiku', model: 'anthropic/claude-haiku' },
                { value: 'or|gpt-5', label: 'GPT-5', model: 'openai/gpt-5' },
            ],
        },
    ];
    const listed = (provider: string | null, query: string) => logic.modelMenuModels(groups, provider, query).map(({ group, option }) => `${group.provider}:${option.label}`);
    expect(listed('or', '')).toEqual(['or:Claude Haiku', 'or:GPT-5']);
    expect(listed('gone', ''), 'a provider that went falls back to the first').toEqual(['claude_code:Opus 5.5', 'claude_code:Haiku 5.5']);
    expect(listed('claude_code', 'haiku')).toEqual(['claude_code:Haiku 5.5', 'or:Claude Haiku']);
    expect(listed('claude_code', 'openai gpt')).toEqual(['or:GPT-5']);
    expect(listed('claude_code', 'nothing')).toEqual([]);
    expect(logic.modelMenuProvider(groups, 'or|gpt-5')).toBe('or');
    expect(logic.modelMenuProvider(groups, '')).toBe('claude_code');
    expect(logic.modelMenuProvider([], '')).toBe(null);
});

test('a project reads with a capital letter in a sentence, whatever its folder is called', () => {
    expect(['vixen', 'Shop', 'my-app', 'été', ''].map(logic.projectTitle)).toEqual(['Vixen', 'Shop', 'My-app', 'Été', '']);
});

// ---- Plans ---------------------------------------------------------------------------------

const modes = [
    { value: 'plan', label: 'Plan' },
    { value: 'auto', label: 'Auto' },
    { value: 'acceptEdits', label: 'Accept edits' },
];

function plan(fields: Partial<logic.PermissionEntry> = {}): logic.PermissionEntry {
    return { kind: 'permission', request_id: 'plan-1', tool_name: 'ExitPlanMode', summary: '', input: { plan: '1. Add shout()' }, decision: null, ...fields };
}

function question(fields: Partial<logic.PermissionEntry> = {}): logic.PermissionEntry {
    const input: logic.PermissionEntry['input'] = { question: 'Which colour?', options: [{ label: 'Red' }, { label: 'Blue', description: 'As the logo' }], multiple: false };
    return { kind: 'permission', request_id: 'q1', tool_name: 'ask_user', summary: 'Which colour?', input, decision: null, ...fields };
}

test('a question is a permission card for ask_user, with its options', () => {
    expect(logic.isQuestion(question())).toBe(true);
    expect(logic.isQuestion(permission())).toBe(false);
    expect(logic.isPlan(question())).toBe(false);
    expect(logic.questionOf(question().input)).toStrictEqual({
        question: 'Which colour?',
        options: [
            { label: 'Red', description: '' },
            { label: 'Blue', description: 'As the logo' },
        ],
        multiple: false,
    });
    expect(logic.questionOf(null)).toStrictEqual({ question: '', options: [], multiple: false });
    expect(logic.questionOf({ question: 3, options: ['Red', null, { label: 1 }] })).toStrictEqual({ question: '', options: [], multiple: false });
});

test('picking an option replaces the one before, unless several can be picked', () => {
    const one = logic.questionOf(question().input);
    expect(logic.togglePicked(one, ['Red'], 'Blue')).toStrictEqual(['Blue']);
    expect(logic.togglePicked(one, ['Blue'], 'Blue')).toStrictEqual([]);
    expect(logic.togglePicked({ ...one, multiple: true }, ['Red'], 'Blue')).toStrictEqual(['Red', 'Blue']);
    expect(logic.hasAnswer({ picked: [], text: '  ' })).toBe(false);
    expect(logic.hasAnswer({ picked: ['Red'], text: '' })).toBe(true);
    expect(logic.hasAnswer({ picked: [], text: 'Green' })).toBe(true);
});

test('a question says how it ended, and the status line what it waits for', () => {
    expect(logic.questionOutcome(question())).toBeNull();
    expect(logic.questionOutcome(question({ decision: true, answer: { picked: ['Blue'], text: '' } }))?.label).toBe('Answered');
    expect(logic.questionOutcome(question({ decision: false }))?.label).toBe('Not answered');
    expect(logic.activity([question()], 'needs_you')?.verb).toBe('Waiting for your answer above');
    expect(logic.activity([permission(), question({ decision: true })], 'needs_you')?.verb).toBe('Waiting for your approval above');
});

test('a plan is a permission card for ExitPlanMode, and its text is the plan', () => {
    expect(logic.isPlan(plan())).toBe(true);
    expect(logic.isPlan(permission())).toBe(false);
    expect(logic.isPlan(undefined)).toBe(false);
    expect(logic.planText(plan().input)).toBe('1. Add shout()');
    expect(logic.planText(null)).toBe('');
    expect(logic.planText({ plan: 3 })).toBe('');
});

test('an approved plan goes on in the Settings mode by default, and never stays in Plan', () => {
    const after = logic.modesAfterPlan(modes, 'acceptEdits');
    expect(after.modes.map((mode) => mode.value)).toStrictEqual(['auto', 'acceptEdits']);
    expect(after.picked).toBe('acceptEdits');
    expect(logic.modesAfterPlan(modes, 'plan').picked).toBe('auto');
});

test('a plan card says how it was answered', () => {
    expect(logic.planOutcome(plan(), modes)).toBeNull();
    expect(logic.planOutcome(plan({ decision: true, review: { answer: 'approved', mode: 'acceptEdits', edited: false } }), modes)).toStrictEqual({
        label: 'Approved · Accept edits',
        tone: 'approved',
    });
    expect(logic.planOutcome(plan({ decision: true, review: { answer: 'approved', mode: 'auto', edited: true } }), modes)?.label).toBe('Approved as you edited it · Auto');
    expect(logic.planOutcome(plan({ decision: false, review: { answer: 'revised', feedback: 'Use a table.' } }), modes)).toStrictEqual({
        label: 'Sent back',
        tone: 'revised',
        feedback: 'Use a table.',
    });
    expect(logic.planOutcome(plan({ decision: false }), modes)?.tone).toBe('closed');
});

test('toggling plan mode goes into Plan, and back to the mode the agent would otherwise run in', () => {
    expect(logic.togglePlan('auto', 'auto')).toBe('plan');
    expect(logic.togglePlan('plan', 'acceptEdits')).toBe('acceptEdits');
    expect(logic.togglePlan('plan', 'plan')).toBe('auto');
});

test('a message’s Copy button copies the user’s words or the agent’s Markdown, and nothing else', () => {
    expect(logic.copyableText({ kind: 'user', text: 'Fix the **login**' })).toBe('Fix the **login**');
    expect(logic.copyableText({ kind: 'assistant', text: 'Done: `npm test` passes.' })).toBe('Done: `npm test` passes.');
    expect(logic.copyableText({ kind: 'assistant', text: '  ' })).toBeNull();
    expect(logic.copyableText({ kind: 'notice', text: 'Merged.', is_error: false })).toBeNull();
    expect(logic.copyableText(undefined)).toBeNull();
});

test('a reply still being written gets no Copy button until the agent stops', () => {
    const entries: Entry[] = [
        { kind: 'user', text: 'Hi' },
        { kind: 'assistant', text: 'Writ' },
    ];
    expect(logic.isLiveReply(entries, 1, 'working')).toBe(true);
    expect(logic.isLiveReply(entries, 1, 'idle')).toBe(false);
    expect(logic.isLiveReply([...entries, { kind: 'notice', text: 'Done.', is_error: false }], 1, 'working')).toBe(false);
    expect(logic.isLiveReply(entries, 0, 'working')).toBe(false);
});

test('scrolling up stops following new text, and scrolling back to the bottom follows again', () => {
    expect(logic.followsAfterScroll(true, 900, 880, 40), 'a small scroll up is enough').toBe(false);
    expect(logic.followsAfterScroll(false, 500, 600, 300), 'scrolling down but not to the bottom').toBe(false);
    expect(logic.followsAfterScroll(false, 500, 880, logic.AT_BOTTOM_PX), 'back at the bottom').toBe(true);
    expect(logic.followsAfterScroll(true, 800, 900, 200), 'Vixen scrolling down keeps following').toBe(true);
});

test('the arrow back to the newest text shows once the reader is more than a screenful up', () => {
    expect(logic.isFarUp(601, 600)).toBe(true);
    expect(logic.isFarUp(600, 600), 'still close').toBe(false);
    expect(logic.isFarUp(0, 0), 'out of sight').toBe(false);
});

test('a new task builds only on a task of its project that changed something and is between turns', () => {
    const tasks = [
        agent({ id: 'done', project_id: 'shop', base_commit: 'abc', status: 'idle' }),
        agent({ id: 'busy', project_id: 'shop', base_commit: 'abc', status: 'working' }),
        agent({ id: 'looking', project_id: 'shop', base_commit: '', looking: true, status: 'idle' }),
        agent({ id: 'worker', project_id: 'shop', base_commit: 'abc', role: 'worker', parent_id: 'done', status: 'idle' }),
        agent({ id: 'elsewhere', project_id: 'blog', base_commit: 'abc', status: 'idle' }),
    ];
    expect(logic.stackable(tasks, 'shop').map((task) => task.id)).toEqual(['done']);
    expect(logic.stackChoiceShown(tasks, 'shop', 'done')).toBe('done');
    expect(logic.stackChoiceShown(tasks, 'shop', 'busy'), 'one that started working is no longer shown, so not sent').toBeNull();
    expect(logic.stackChoiceShown(tasks, 'blog', 'done'), 'nor one of another project').toBeNull();
    expect(logic.afterChoiceShown(tasks, 'shop', 'busy')).toBe('busy');
    expect(logic.afterChoiceShown(tasks, 'shop', 'worker'), 'a worker is never waited for').toBeNull();
});

test('a pull request linked in the message counts only when it is one of the project’s', () => {
    const own = ['acme/shop'];
    const link = { url: 'https://github.com/acme/shop/pull/12', number: 12 };
    expect(logic.pullRequestIn('Finish https://github.com/Acme/Shop/pull/12/files, please', own)).toEqual(link);
    expect(logic.pullRequestIn('As in https://github.com/other/lib/pull/3, but for https://github.com/acme/shop/pull/12.', own)).toEqual(link);
    for (const text of ['', 'https://github.com/other/lib/pull/3', 'https://github.com/acme/shop/issues/12', 'acme/shop#12']) {
        expect(logic.pullRequestIn(text, own), text).toBeNull();
    }
});

test('a task works on a linked pull request, else on the picked branch when asked, and never when it builds on a task', () => {
    const link = { url: 'https://github.com/acme/shop/pull/12', number: 12 };
    expect(logic.workOn(link, null, 'develop', true, false)).toEqual({ pullRequest: link.url, onBranch: null });
    expect(logic.workOn(link, link.url, 'develop', true, false), 'switched off for this one').toEqual({ pullRequest: null, onBranch: 'develop' });
    expect(logic.workOn(null, null, 'develop', false, false), 'a new branch by default').toEqual({ pullRequest: null, onBranch: null });
    expect(logic.workOn(link, null, 'develop', true, true)).toEqual({ pullRequest: null, onBranch: null });
});

test('discarding and deleting say whether the branch goes too, and escape its name', () => {
    const made = { branch: 'vixen/<b>', existing_branch: false };
    const existing = { branch: 'feature/<b>', existing_branch: true };
    for (const note of [logic.discardNote, logic.deleteNote]) {
        expect(note(made)).toContain('vixen/&lt;b&gt;');
        expect(note(made)).not.toContain('stays');
        expect(note(existing)).toContain('<code>feature/&lt;b&gt;</code> stays, with its commits');
    }
});

test('the Commit row says what a task that merges on its own waits for', () => {
    const wish = { on: true, review: false, rounds: 0, reviewer: null };
    expect(logic.mergeWhenReadyLabel(agent())).toBeNull();
    expect(logic.mergeWhenReadyLabel(agent({ merge_when_ready: wish }))).toBe('Merges when ready');
    expect(logic.mergeWhenReadyLabel(agent({ merge_when_ready: { ...wish, review: true } }))).toBe('Merges after review');
    expect(logic.mergeWhenReadyLabel(agent({ merge_when_ready: { ...wish, review: true, reviewer: 'r1' } }))).toBe('Being reviewed');
    expect(logic.mergeWhenReadyLabel(agent({ merge_when_ready: wish, pull_request: 'https://github.com/acme/app/pull/7' }))).toBe('Merges when green');
    expect(logic.mergesWhenReady(agent({ merge_when_ready: { ...wish, review: true } }), true)).toBe(true);
    expect(logic.mergesWhenReady(agent({ merge_when_ready: { ...wish, review: true } }), false)).toBe(false);
});

test('discarding a lead takes its workers and theirs along, and nothing else', () => {
    const agents = [agent({ id: 'lead' }), agent({ id: 'worker', parent_id: 'lead' }), agent({ id: 'reviewer', parent_id: 'worker' }), agent({ id: 'other' })];
    expect(logic.goingWith(agents, 'lead')).toEqual(['lead', 'worker', 'reviewer']);
    expect(logic.goingWith(agents, 'other')).toEqual(['other']);
    expect(logic.removingLabel(true)).toBe('Deleting');
    expect(logic.removingLabel(false)).toBe('Discarding');
});

test('a stacked task, a worker and a task that can only be merged here are offered a merge, which names where the work goes', () => {
    const below = agent({ id: 'below', title: 'Add login', branch: 'vixen/add-login' });
    expect(logic.mergeWording(agent({ base_branch: 'main' }), [below]), 'not into the base branch').toBeNull();
    const stacked = logic.mergeWording(agent({ stacked_on: 'below', base_branch: 'vixen/add-login' }), [below]);
    expect(stacked?.menu).toBe('Commit & Merge into the Task Below');
    expect(stacked?.into).toBe('“Add login”, which it builds on');
    // The task below was merged since: it builds on the base branch, which isn't offered.
    expect(logic.mergeWording(agent({ stacked_on: 'below', base_branch: 'main' }), [below])).toBeNull();
    expect(logic.mergeWording(agent({ role: 'worker' }), [below])?.menu).toBe('Commit & Merge into Lead');
    expect(logic.mergeWording(agent({ base_branch: 'main' }), [below], true, true)).toMatchObject({ menu: 'Commit & Merge into main', pushes: true });
    expect(logic.mergeWording(agent({ role: 'reviewer' }), [below], true)).toBeNull();
});

test('the guessed check is offered until the field holds it', () => {
    const suggested = 'php artisan test --parallel --processes=$VIXEN_TEST_PROCESSES';
    expect(logic.checkOffer('', suggested)).toBe(suggested);
    expect(logic.checkOffer('php artisan test', suggested), 'a check of the user’s own can be swapped').toBe(suggested);
    expect(logic.checkOffer(` ${suggested}\n`, suggested)).toBeNull();
    expect(logic.checkOffer('', null), 'nothing guessed, nothing offered').toBeNull();
    expect(logic.checkOffer('', '  ')).toBeNull();
});

test('entries reported while a conversation loads are put in their places once it has loaded', () => {
    const loaded: Entry[] = [{ kind: 'user', text: 'Fix the cart.' }];
    const tool: Entry = { kind: 'tool', id: 't1', name: 'Read', summary: 'cart.js', input: {}, output: null, is_error: false };
    const done: Entry = { ...tool, output: 'Read 40 lines' };
    const reply: Entry = { kind: 'assistant', text: 'Fixed.' };
    const replayed = logic.replayEntries(loaded, [
        { index: 1, entry: tool },
        { index: 1, entry: done },
        { index: 2, entry: reply },
    ]);
    expect(replayed).toStrictEqual([loaded[0], done, reply]);
    expect(loaded, 'the loaded transcript is left as it was').toHaveLength(1);
});

test('what an agent is doing is still told when its conversation has a gap', () => {
    const entries: Entry[] = [{ kind: 'user', text: 'Fix the cart.' }];
    const gapped = logic.applyEntry(entries, 2, { kind: 'tool', id: 't2', name: 'Bash', summary: 'npm test', input: {}, output: null, is_error: false });
    expect(logic.activity(gapped, 'working')?.verb).toBe('Running');
    const ending = logic.applyEntry(entries, 3, { kind: 'thinking', text: '', duration_ms: 0, live: true });
    expect(() => logic.activity(ending, 'working')).not.toThrow();
});

test('a message that could not be sent goes back in the composer, above what was typed since', () => {
    expect(logic.restoredDraft('Fix the cart.', '')).toBe('Fix the cart.');
    expect(logic.restoredDraft('Fix the cart.', '  ')).toBe('Fix the cart.');
    expect(logic.restoredDraft('Fix the cart.', 'And the tests.')).toBe('Fix the cart.\nAnd the tests.');
});

test('what is typed while a task starts stays in the new-task box, without the message that went', () => {
    expect(logic.draftAfterStart('Fix the cart.', 'Fix the cart.')).toBe('');
    expect(logic.draftAfterStart('Fix the cart.', 'Fix the cart.\nThen the tests.')).toBe('Then the tests.');
    expect(logic.draftAfterStart('Fix the cart.', 'Something else')).toBe('Something else');
    expect(logic.draftAfterStart('Fix the cart.', '')).toBe('');
});

test('an action started again while it is under way does nothing, and can run again once it has finished or failed', async () => {
    const once = logic.oneAtATime();
    const ran: string[] = [];
    let finish = () => {};
    const first = once('send:a', () => new Promise<void>((done) => ((finish = done), ran.push('first'))));
    await once('send:a', async () => void ran.push('again'));
    await once('send:b', async () => void ran.push('other agent'));
    expect(once.has('send:a'), 'under way').toBe(true);
    expect(once.has('send:b'), 'finished').toBe(false);
    finish();
    await first;
    await once('send:a', () => Promise.reject(new Error('refused'))).catch(() => ran.push('failed'));
    await once('send:a', async () => void ran.push('after'));
    expect(ran).toStrictEqual(['first', 'other agent', 'failed', 'after']);
    expect(once.has('send:a')).toBe(false);
});

test("the box for a comment shows only on the line and the agent's diff it was opened on", () => {
    const draft = { agentId: 'a', path: 'server.js', line: 2, side: 'new' as const };
    expect(logic.writingCommentOn(draft, 'a', 'server.js', { number: 2, side: 'new' })).toBe(true);
    expect(logic.writingCommentOn(draft, 'b', 'server.js', { number: 2, side: 'new' }), "another agent's diff").toBe(false);
    expect(logic.writingCommentOn(draft, 'a', 'server.js', { number: 2, side: 'old' })).toBe(false);
    expect(logic.writingCommentOn(draft, 'a', 'cart.js', { number: 2, side: 'new' })).toBe(false);
    expect(logic.writingCommentOn(null, 'a', 'server.js', { number: 2, side: 'new' })).toBe(false);
});

test('a comment’s line is in the changes only in its own file and on its own side', () => {
    const files = [
        fileDiff({
            path: 'server.js',
            hunks: [
                {
                    header: '@@ -1,2 +1,1 @@',
                    lines: [
                        { kind: 'context', old_number: 1, new_number: 1, text: 'start();' },
                        { kind: 'removed', old_number: 2, new_number: null, text: 'stop();' },
                    ],
                },
            ],
        }),
        fileDiff({ path: 'logo.png', binary: true }),
    ];
    expect(logic.lineInDiff(files, { path: 'server.js', line: 1, side: 'new' })).toBe(true);
    expect(logic.lineInDiff(files, { path: 'server.js', line: 2, side: 'old' })).toBe(true);
    expect(logic.lineInDiff(files, { path: 'server.js', line: 2, side: 'new' }), 'only removed').toBe(false);
    expect(logic.lineInDiff(files, { path: 'logo.png', line: 1, side: 'new' })).toBe(false);
    expect(logic.lineInDiff([], { path: 'server.js', line: 1, side: 'new' }), 'everything undone').toBe(false);
    expect(logic.lineName({ line: 2, side: 'old' })).toBe('removed line 2');
    expect(logic.lineName({ line: 1, side: 'new' })).toBe('line 1');
});

test('the pictures of a conversation are its messages’ images and its tools’ screenshots', () => {
    const entries: Entry[] = [
        { kind: 'user', text: 'Like this.', images: ['/data/a.png', '/data/b.png'] },
        { kind: 'tool', id: 't1', name: 'browser_screenshot', summary: '', input: {}, output: 'Taken', is_error: false, image: '/data/shot.png' },
        { kind: 'tool', id: 't2', name: 'Read', summary: 'cart.js', input: {}, output: 'Read', is_error: false },
        { kind: 'assistant', text: 'Done.' },
    ];
    expect(logic.imagePaths(entries)).toStrictEqual(['/data/a.png', '/data/b.png', '/data/shot.png']);
});

test('a project follows the Settings page for auto-start until it picks always or never', () => {
    for (const setting of [null, true, false]) expect(logic.autoStartSetting(logic.autoStartChoice(setting))).toBe(setting);
    expect(logic.autoStartChoice(undefined)).toBe('');
    expect(logic.autoStartSetting('something else')).toBeNull();
    expect(logic.AUTO_START_CHOICES.map((choice) => choice.value)).toEqual(['', 'on', 'off']);
});

test('a task on hold leaves every other section with its team, whatever its status', () => {
    const on_hold = { at: '2026-12-15T10:00:00Z', until: null };
    const agents = [
        agent({ id: 'lead', on_hold }),
        agent({ id: 'worker', parent_id: 'lead' }),
        agent({ id: 'queued', status: 'queued', on_hold }),
        agent({ id: 'limited', limit_wait: { until: 1, whole_plan: true }, on_hold: { ...on_hold, until: '2026-12-16T10:00:00Z' } }),
    ];
    const { held, ...others } = logic.sectionFamilies(agents);
    expect(held.map((family) => family.agent.id)).toStrictEqual(['limited', 'lead', 'queued']);
    expect(held[1].children.map((child) => child.id)).toStrictEqual(['worker']);
    expect(Object.values(others).flat()).toStrictEqual([]);
});
