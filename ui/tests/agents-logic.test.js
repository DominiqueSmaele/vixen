const { test } = require('node:test');
const assert = require('node:assert/strict');
const logic = require('../agents-logic.js');

test('markdown escapes html before adding any tags', () => {
    const html = logic.renderMarkdown('<script>alert(1)</script> and **bold**');
    assert.ok(!html.includes('<script>'));
    assert.ok(html.includes('&lt;script&gt;'));
    assert.ok(html.includes('<strong>bold</strong>'));
});

test('markdown renders inline code without formatting inside it', () => {
    const html = logic.renderMarkdown('Run `php artisan test **x**` now');
    assert.ok(html.includes('<code>php artisan test **x**</code>'), html);
});

test('markdown renders fenced code blocks with their language', () => {
    const html = logic.renderMarkdown('Before\n```php\n$a = "<b>";\n```\nAfter');
    assert.ok(html.includes('<pre class="md-code" data-language="php"><code>$a = &quot;&lt;b&gt;&quot;;</code></pre>'), html);
    assert.ok(html.startsWith('<p>Before</p>'), html);
    assert.ok(html.endsWith('<p>After</p>'), html);
});

test('markdown renders headings, bullet and numbered lists', () => {
    const html = logic.renderMarkdown('## Changes\n- one\n- two\n\n1. first\n2. second');
    assert.ok(html.includes('<h4>Changes</h4>'), html);
    assert.ok(html.includes('<ul><li>one</li><li>two</li></ul>'), html);
    assert.ok(html.includes('<ol><li>first</li><li>second</li></ol>'), html);
});

test('markdown joins indented continuation lines into the list item', () => {
    const html = logic.renderMarkdown('- **Cause:** the box\n  selects nothing');
    assert.ok(html.includes('<li><strong>Cause:</strong> the box selects nothing</li>'), html);
});

test('markdown renders pipe tables', () => {
    const html = logic.renderMarkdown('| Part | Effort |\n|---|---|\n| Mail | Easy |\n| GUI | Medium |');
    assert.ok(html.includes('<th>Part</th><th>Effort</th>'), html);
    assert.ok(html.includes('<tr><td>Mail</td><td>Easy</td></tr>'), html);
    assert.ok(html.includes('<tr><td>GUI</td><td>Medium</td></tr>'), html);
});

test('markdown only links http(s) urls', () => {
    const safe = logic.renderMarkdown('[docs](https://laravel.com/docs)');
    assert.ok(safe.includes('<a href="#" data-href="https://laravel.com/docs">docs</a>'), safe);

    const unsafe = logic.renderMarkdown('[x](javascript:alert(1))');
    assert.ok(!unsafe.includes('<a'), unsafe);
});

test('markdown keeps line breaks inside a paragraph', () => {
    assert.equal(logic.renderMarkdown('one\ntwo'), '<p>one<br>two</p>');
});

test('formats durations', () => {
    assert.equal(logic.formatDuration(4_400), '4s');
    assert.equal(logic.formatDuration(95_000), '1m 35s');
    assert.equal(logic.formatDuration(3_900_000), '1h 05m');
    assert.equal(logic.formatDuration(undefined), '0s');
});

test('formats token counts', () => {
    assert.equal(logic.formatTokens(950), '950');
    assert.equal(logic.formatTokens(12_345), '12k');
    assert.equal(logic.formatTokens(1_234_567), '1.2M');
    assert.equal(logic.formatTokens(23_456_789), '23M');
    const tokens = { input: 800, cache_read: 12_000, cache_write: 0, output: 95 };
    assert.equal(logic.tokenTotal(tokens), 12_895);
    assert.equal(logic.tokenTotal(undefined), 0);
    assert.equal(logic.tokenBreakdown(tokens), '800 new input · 12k cached · 95 output');
});

test('formats costs', () => {
    assert.equal(logic.formatCost(0), '$0');
    assert.equal(logic.formatCost(0.004), '<$0.01');
    assert.equal(logic.formatCost(1.234), '$1.23');
});

test('describes every agent status', () => {
    const label = (status, unseen = false) => logic.statusInfo({ status, unseen });
    assert.deepEqual(label('preparing'), { label: 'Setting up', tone: 'busy' });
    assert.deepEqual(label('working'), { label: 'Working', tone: 'busy' });
    assert.deepEqual(label('needs_you'), { label: 'Needs you', tone: 'attention' });
    assert.deepEqual(label('failed'), { label: 'Failed', tone: 'error' });
    assert.deepEqual(label('idle', true), { label: 'Ready for review', tone: 'ready' });
    assert.deepEqual(label('idle'), { label: 'Idle', tone: 'idle' });
});

test('knows which agents need attention', () => {
    assert.equal(logic.needsAttention({ status: 'needs_you', unseen: false }), true);
    assert.equal(logic.needsAttention({ status: 'idle', unseen: true }), true);
    assert.equal(logic.needsAttention({ status: 'failed', unseen: true }), true);
    assert.equal(logic.needsAttention({ status: 'working', unseen: true }), false);
    assert.equal(logic.needsAttention({ status: 'idle', unseen: false }), false);
});

test('opens on an agent asking for permission before one that finished', () => {
    const agents = [
        { id: 'done-late', status: 'idle', unseen: true, updated_at: '2026-12-15T12:00:00+01:00' },
        { id: 'asking', status: 'needs_you', unseen: true, updated_at: '2026-12-15T09:00:00+01:00' },
        { id: 'busy', status: 'working', unseen: false, updated_at: '2026-12-15T13:00:00+01:00' },
    ];
    assert.equal(logic.firstNeedingAttention(agents).id, 'asking');
    assert.equal(logic.firstNeedingAttention(agents.filter((agent) => agent.id !== 'asking')).id, 'done-late');
    assert.equal(logic.firstNeedingAttention([agents[2]]), null);
});

test('groups agents under their project, oldest first', () => {
    const projects = [{ id: 'a' }, { id: 'b' }];
    const agents = [
        { id: '2', project_id: 'a', created_at: '2026-12-15T10:00:00+01:00' },
        { id: '1', project_id: 'a', created_at: '2026-12-15T09:00:00+01:00' },
        { id: '3', project_id: 'b', created_at: '2026-12-15T11:00:00+01:00' },
    ];
    const groups = logic.groupAgents(projects, agents);
    assert.deepEqual(
        groups.map((group) => group.agents.map((agent) => agent.id)),
        [['1', '2'], ['3']],
    );
});

test('totals a diff', () => {
    const totals = logic.diffTotals([
        { additions: 3, deletions: 1 },
        { additions: 2, deletions: 0 },
    ]);
    assert.deepEqual(totals, { files: 2, additions: 5, deletions: 1 });
});

test('only lets finished agents with a worktree be merged', () => {
    assert.equal(logic.canFinish({ status: 'idle', base_commit: 'abc' }), true);
    assert.equal(logic.canFinish({ status: 'failed', base_commit: 'abc' }), true);
    assert.equal(logic.canFinish({ status: 'working', base_commit: 'abc' }), false);
    assert.equal(logic.canFinish({ status: 'needs_you', base_commit: 'abc' }), false);
    assert.equal(logic.canFinish({ status: 'failed', base_commit: '' }), false);
});

test('applies transcript entries by index without mutating', () => {
    const entries = [{ kind: 'user' }];
    const appended = logic.applyEntry(entries, 1, { kind: 'assistant' });
    const replaced = logic.applyEntry(appended, 0, { kind: 'notice' });
    assert.deepEqual(entries, [{ kind: 'user' }]);
    assert.deepEqual(replaced, [{ kind: 'notice' }, { kind: 'assistant' }]);
});

test('upserts items by id', () => {
    const list = [{ id: 'a', n: 1 }];
    assert.deepEqual(logic.upsertById(list, { id: 'a', n: 2 }), [{ id: 'a', n: 2 }]);
    assert.deepEqual(logic.upsertById(list, { id: 'b', n: 3 }), [
        { id: 'a', n: 1 },
        { id: 'b', n: 3 },
    ]);
});

test('describes tool input: a command as is, anything else as json', () => {
    assert.equal(logic.describeInput({ command: 'ls -la' }), 'ls -la');
    assert.equal(logic.describeInput({ file_path: '/a' }), '{\n  "file_path": "/a"\n}');
    assert.equal(logic.describeInput(null), '');
});

test('collapses consecutive tool calls into one block', () => {
    const entries = [
        { kind: 'user' },
        { kind: 'tool', name: 'Read' },
        { kind: 'tool', name: 'Edit' },
        { kind: 'tool', name: 'Read' },
        { kind: 'assistant' },
        { kind: 'tool', name: 'Bash' },
        { kind: 'permission' },
        { kind: 'tool', name: 'Bash' },
    ];
    assert.deepEqual(logic.groupEntries(entries), [
        { kind: 'entry', index: 0 },
        { kind: 'tools', indices: [1, 2, 3] },
        { kind: 'entry', index: 4 },
        { kind: 'tools', indices: [5] },
        { kind: 'entry', index: 6 },
        { kind: 'tools', indices: [7] },
    ]);
    assert.equal(logic.toolNames(entries, [1, 2, 3]), 'Read, Edit');
});

test('sorts agents into sidebar sections, newest first', () => {
    const agent = (id, status, unseen, minute) => ({ id, status, unseen, updated_at: `2026-12-15T10:${minute}:00+01:00` });
    const sections = logic.sectionAgents([
        agent('asking', 'needs_you', true, '01'),
        agent('crashed', 'failed', true, '02'),
        agent('old-failure', 'failed', false, '03'),
        agent('busy', 'working', false, '04'),
        agent('setting-up', 'preparing', false, '05'),
        agent('done', 'idle', true, '06'),
        agent('seen', 'idle', false, '07'),
    ]);
    const ids = (list) => list.map((item) => item.id);
    assert.deepEqual(ids(sections.attention), ['crashed', 'asking']);
    assert.deepEqual(ids(sections.working), ['setting-up', 'busy']);
    assert.deepEqual(ids(sections.ready), ['done']);
    assert.deepEqual(ids(sections.settled), ['seen', 'old-failure']);
});

test('filters agents on title, branch and project with every word', () => {
    const projects = [
        { id: 'p1', name: 'allinmotion' },
        { id: 'p2', name: 'vixen' },
    ];
    const agents = [
        { id: '1', project_id: 'p1', title: 'Fix mail filter', branch: 'vixen/fix-mail-filter' },
        { id: '2', project_id: 'p2', title: 'Dark mode', branch: 'vixen/dark-mode' },
    ];
    const ids = (query) => logic.filterAgents(agents, projects, query).map((agent) => agent.id);
    assert.deepEqual(ids(''), ['1', '2']);
    assert.deepEqual(ids('mail'), ['1']);
    assert.deepEqual(ids('ALLINMOTION filter'), ['1']);
    assert.deepEqual(ids('dark-mode'), ['2']);
    assert.deepEqual(ids('mail dark'), []);
});

test('gives each project a stable two-letter badge', () => {
    assert.equal(logic.projectBadge('allinmotion').letters, 'AL');
    assert.equal(logic.projectBadge('demo-project').letters, 'DP');
    assert.equal(logic.projectBadge('t3 code').letters, 'TC');
    assert.deepEqual(logic.projectBadge('vixen'), logic.projectBadge('vixen'));
    assert.match(logic.projectBadge('vixen').color, /^#[0-9a-f]{6}$/);
});

test('agents started by another agent are listed under it, in its most urgent section', () => {
    const at = (minute) => `2026-12-15T10:${String(minute).padStart(2, '0')}:00`;
    const agents = [
        { id: 'lead', role: 'lead', status: 'idle', unseen: false, created_at: at(0), updated_at: at(1) },
        { id: 'w2', role: 'worker', parent_id: 'lead', status: 'idle', unseen: false, created_at: at(3), updated_at: at(3) },
        { id: 'w1', role: 'worker', parent_id: 'lead', status: 'needs_you', unseen: true, created_at: at(2), updated_at: at(2) },
        { id: 'solo', role: 'solo', status: 'idle', unseen: false, created_at: at(4), updated_at: at(9) },
        { id: 'orphan', role: 'reviewer', parent_id: 'gone', status: 'working', unseen: false, created_at: at(5), updated_at: at(5) },
    ];
    const sections = logic.sectionFamilies(agents);
    assert.deepEqual(
        sections.attention.map((family) => family.agent.id),
        ['lead'],
    );
    assert.deepEqual(
        sections.attention[0].children.map((agent) => agent.id),
        ['w1', 'w2'],
        'oldest first',
    );
    assert.deepEqual(
        sections.working.map((family) => family.agent.id),
        ['orphan'],
    );
    assert.deepEqual(
        sections.settled.map((family) => family.agent.id),
        ['solo'],
    );
    assert.equal(logic.roleLabel(agents[0]), 'Lead');
    assert.equal(logic.roleLabel(agents[3]), '');
});

test('agents changing the same files are warned about, reviewers aside', () => {
    const agent = { id: 'a', project_id: 'p', worktree: '/w/a', changed_files: ['src/app.js', 'README.md'], base_files: ['README.md', 'other.txt'] };
    const agents = [
        agent,
        { id: 'b', project_id: 'p', worktree: '/w/b', changed_files: ['src/app.js', 'x.js'] },
        { id: 'c', project_id: 'p', worktree: '/w/c', changed_files: ['y.js'] },
        { id: 'r', project_id: 'p', worktree: '/w/a', role: 'reviewer', changed_files: ['src/app.js'] },
        { id: 'd', project_id: 'q', worktree: '/w/d', changed_files: ['src/app.js'] },
    ];
    const found = logic.overlaps(agent, agents);
    assert.deepEqual(
        found.map((overlap) => [overlap.agent.id, overlap.files]),
        [['b', ['src/app.js']]],
    );
    assert.deepEqual(logic.baseClashes(agent), ['README.md']);
    assert.equal(logic.fileList(['a/b/one.rs', 'two.rs', 'three.rs', 'four.rs', 'five.rs']), 'one.rs, two.rs, three.rs and 2 more');
});

test('queued tasks get a section of their own, oldest first, and only open tasks can be followed', () => {
    const agents = [
        { id: 'q2', status: 'queued', created_at: '2026-12-15T10:02', updated_at: '2026-12-15T10:09', project_id: 'p' },
        { id: 'q1', status: 'queued', created_at: '2026-12-15T10:01', updated_at: '2026-12-15T10:01', project_id: 'p' },
        { id: 'w', status: 'working', created_at: '2026-12-15T10:00', updated_at: '2026-12-15T10:00', project_id: 'p' },
        { id: 'child', parent_id: 'w', role: 'worker', status: 'idle', created_at: '2026-12-15T10:03', updated_at: '2026-12-15T10:03', project_id: 'p' },
        { id: 'elsewhere', status: 'idle', created_at: '2026-12-15T10:04', updated_at: '2026-12-15T10:04', project_id: 'other' },
    ];
    assert.deepEqual(
        logic.sectionFamilies(agents).queued.map((family) => family.agent.id),
        ['q1', 'q2'],
    );
    assert.deepEqual(
        logic.followable(agents, 'p').map((agent) => agent.id),
        ['q2', 'q1', 'w'],
    );
});

test('the sidebar puts tasks to look at on top and working and settled ones in groups below', () => {
    const family = (id) => ({ agent: { id }, children: [] });
    const sections = { attention: [family('asks')], working: [family('busy')], queued: [family('waits')], ready: [family('done')], settled: [family('old')] };
    const ids = (list) => list.map((item) => item.agent.id);

    const layout = logic.sidebarLayout(sections, false);
    assert.deepEqual(ids(layout.top), ['asks', 'done', 'waits']);
    assert.deepEqual(ids(layout.working), ['busy']);
    assert.deepEqual(ids(layout.settled), ['old']);

    const searched = logic.sidebarLayout(sections, true);
    assert.deepEqual(ids(searched.top), ['asks', 'busy', 'waits', 'done', 'old'], 'a search shows every match in one list');
    assert.equal(searched.working.length + searched.settled.length, 0);
});

test('the selected task stays in sight instead of hiding in a closed group', () => {
    const family = (id, children = []) => ({ agent: { id }, children: children.map((child) => ({ id: child })) });
    const sections = { attention: [], working: [family('busy')], queued: [], ready: [], settled: [family('lead', ['worker']), family('old')] };
    const ids = (list) => list.map((item) => item.agent.id);

    const closed = logic.sidebarLayout(sections, false, 'worker', { working: true, settled: false });
    assert.deepEqual(ids(closed.top), ['lead'], "a worker brings its lead's family along");
    assert.deepEqual(ids(closed.settled), ['old']);

    const opened = logic.sidebarLayout(sections, false, 'lead', { working: true, settled: true });
    assert.deepEqual(ids(opened.top), [], 'in an open group it stays where it was clicked');
    assert.deepEqual(ids(opened.settled), ['lead', 'old']);
});

test('files can be restored to before a message with a snapshot, between turns', () => {
    const agent = {
        status: 'idle',
        checkpoints: [
            { entry: 0, commit: 'a' },
            { entry: 4, commit: 'b' },
        ],
    };
    assert.equal(logic.canRestore(agent, 4), true);
    assert.equal(logic.canRestore(agent, 2), false, 'no snapshot for that message');
    assert.equal(logic.canRestore({ ...agent, status: 'working' }, 4), false, 'not while it works');
    assert.equal(logic.canRestore({ status: 'idle' }, 0), false, 'an agent saved before checkpoints has none');
});

test('an agent with a spending limit shows what it spent of it, and stops at it', () => {
    assert.equal(logic.budgetState({ cost_usd: 3 }), null);
    assert.deepEqual(logic.budgetState({ cost_usd: 1.5, budget_usd: 5 }), { spent: 1.5, budget: 5, reached: false, label: '$1.50 of $5.00' });
    assert.equal(logic.budgetState({ cost_usd: 5.02, budget_usd: 5 }).reached, true);
});

test('running a task again starts from its first message and its picks', () => {
    const agent = { project_id: 'p1', title: 'Fix login', choice: { provider: 'x', model: 'm' }, effort: 'high', permission_mode: 'default', base_branch: 'dev', role: 'lead' };
    const entries = [
        { kind: 'notice', text: 'n' },
        { kind: 'user', text: 'Fix the login form' },
        { kind: 'user', text: 'Also the test' },
    ];
    assert.deepEqual(logic.rerunDraft(agent, entries), {
        projectId: 'p1',
        text: 'Fix the login form',
        choice: { provider: 'x', model: 'm' },
        effort: 'high',
        permission: 'default',
        base: 'dev',
        lead: true,
    });
    assert.equal(logic.rerunDraft({ ...agent, role: 'solo' }, undefined).text, 'Fix login', 'without its transcript, the title');
});

test('a template goes in place of an empty prompt, or after what is typed', () => {
    assert.equal(logic.insertTemplate('  ', 'Add tests.'), 'Add tests.');
    assert.equal(logic.insertTemplate('Fix it\n', 'Add tests.'), 'Fix it\n\nAdd tests.');
});

test('a message takes a few small images of known types, and says why it left others out', () => {
    const png = { type: 'image/png', size: 1000 };
    assert.deepEqual(logic.attachable([png], 0), { take: [png], problem: null });
    assert.match(logic.attachable([png, { type: 'application/pdf', size: 10 }], 0).problem, /Only PNG, JPEG, GIF and WebP/);
    assert.match(logic.attachable([{ type: 'image/png', size: 6 * 1024 * 1024 }], 0).problem, /larger than 5 MB/);
    const crowded = logic.attachable([png, png, png], 5);
    assert.equal(crowded.take.length, 1);
    assert.match(crowded.problem, /up to 6 images/);
});

test('a pull request shows its number, and whether it was merged or closed', () => {
    const agent = { pull_request: 'https://github.com/acme/app/pull/7' };
    assert.equal(logic.pullRequestLabel(agent), '#7');
    assert.equal(logic.pullRequestLabel({ ...agent, pull_request_watch: { state: 'MERGED', seen: [] } }), '#7 · Merged');
    assert.equal(logic.pullRequestLabel({ ...agent, pull_request_watch: { state: 'OPEN', seen: [] } }), '#7');
});

test('comments on the diff go to the agent with their file, line and code', () => {
    const comments = [
        { path: 'src/app.rs', line: 12, side: 'new', code: '    let x = 1;', text: 'Use a constant here.' },
        { path: 'old.rs', line: 3, side: 'old', code: '', text: 'Why remove this?' },
    ];
    assert.equal(
        logic.commentsMessage(comments),
        'Comments on your changes:\n\n- `src/app.rs` line 12 (`let x = 1;`): Use a constant here.\n- `old.rs` removed line 3: Why remove this?\n\nWork on each of them, then say what you changed.',
    );
    assert.deepEqual(logic.lineSpot({ old_number: 4, new_number: null }), { number: 4, side: 'old' });
    assert.equal(logic.commentOn(comments[0], 'src/app.rs', { number: 12, side: 'new' }), true);
    assert.equal(logic.commentOn(comments[0], 'src/app.rs', { number: 12, side: 'old' }), false);
});
