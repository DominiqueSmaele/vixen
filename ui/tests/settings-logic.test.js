import { test } from 'vitest';
import assert from 'node:assert/strict';
import { ContextMenu as menu } from '../context-menu.js';
import * as logic from '../settings-logic.js';

test('badges hide at zero and cap at 99+', () => {
    assert.equal(logic.badgeText(0), '');
    assert.equal(logic.badgeText(undefined), '');
    assert.equal(logic.badgeText(7), '7');
    assert.equal(logic.badgeText(99), '99');
    assert.equal(logic.badgeText(120), '99+');
});

test('smtp status covers running, failed and starting', () => {
    assert.deepEqual(logic.smtpStatus({ running: true, port: 2525 }), { tone: 'ok', label: 'Catching mail on 127.0.0.1:2525', detail: '' });

    const failed = logic.smtpStatus({ running: false, port: 2525, error: 'Port 2525 is already in use.' });
    assert.equal(failed.tone, 'error');
    assert.equal(failed.detail, 'Port 2525 is already in use.');

    assert.equal(logic.smtpStatus(null).tone, 'pending');
});

test('an empty sound reads as None', () => {
    assert.equal(logic.soundLabel(''), 'None');
    assert.equal(logic.soundLabel('Glass'), 'Glass');
});

test('every permission mode explains itself', () => {
    for (const mode of logic.permissionModes) assert.ok(logic.permissionHelp(mode.value).length > 10, mode.value);
    assert.equal(logic.permissionHelp('bypassPermissions'), '');
});

test('changing a preference returns a copy and refuses unknown keys', () => {
    const preferences = { model: '', banners: true };
    const changed = logic.withPreference(preferences, 'model', 'opus');
    assert.deepEqual(changed, { model: 'opus', banners: true });
    assert.equal(preferences.model, '', 'original untouched');
    assert.throws(() => logic.withPreference(preferences, 'nope', 1));
});

test('ports must be whole numbers between 1024 and 65535', () => {
    assert.equal(logic.parsePort('2525'), 2525);
    assert.equal(logic.parsePort(' 65535 '), 65535);
    for (const bad of ['', '25', '1023', '65536', '25.5', 'abc', null]) assert.equal(logic.parsePort(bad), null, String(bad));
});

test('the option lists match what the backend accepts', () => {
    assert.deepEqual(
        logic.appearances.map((o) => o.value),
        ['system', 'light', 'dark'],
    );
    assert.deepEqual(
        logic.permissionModes.map((o) => o.value),
        ['auto', 'acceptEdits', 'default'],
    );
    assert.deepEqual(
        logic.claudeCodeTools.map((o) => o.value),
        ['own', 'vixen'],
    );
});

test('each choice of Claude Code tools explains itself, and older settings read as its own', () => {
    assert.match(logic.claudeCodeToolsHelp('vixen'), /Vixen’s tools/);
    assert.match(logic.claudeCodeToolsHelp('own'), /own tools/);
    assert.equal(logic.claudeCodeToolsHelp(undefined), logic.claudeCodeToolsHelp('own'));
});

test('an unknown settings section falls back to the first one', () => {
    assert.equal(logic.sectionOrDefault('providers'), 'providers');
    assert.equal(logic.sectionOrDefault('nope'), 'general');
    assert.equal(logic.sectionOrDefault(null), 'general');
});

test('dated snapshots and tags belong to their model', () => {
    const cases = {
        'claude-opus-4-5-20251101': 'claude-opus-4-5',
        'claude-3-5-sonnet-20241022': 'claude-3-5-sonnet',
        'gpt-4o-2024-08-06': 'gpt-4o',
        'gpt-4-0613': 'gpt-4',
        'gpt-4-1106-preview': 'gpt-4',
        'gemini-2.5-pro-preview-05-06': 'gemini-2.5-pro',
        'gemini-1.5-pro-002': 'gemini-1.5-pro',
        'mistral-large-latest': 'mistral-large',
        'mistral-large-2411': 'mistral-large',
        'llama3.2:1b': 'llama3.2',
        'deepseek/deepseek-r1:free': 'deepseek/deepseek-r1',
        'gpt-5': 'gpt-5',
        'ft:gpt-4o-mini:acme:custom:abc123': 'ft:gpt-4o-mini:acme:custom:abc123',
        o3: 'o3',
        'llama-3.1-8b-instant': 'llama-3.1-8b-instant',
    };
    for (const [id, base] of Object.entries(cases)) assert.equal(logic.baseModelId(id), base, id);
});

test('models are grouped with the alias first and newer versions next', () => {
    const groups = logic.modelGroups([
        { id: 'gpt-4o-2024-05-13', name: '' },
        { id: 'o3', name: '' },
        { id: 'gpt-4o', name: 'GPT-4o' },
        { id: 'gpt-4o-2024-08-06', name: '' },
    ]);
    assert.deepEqual(
        groups.map((group) => group.base),
        ['gpt-4o', 'o3'],
    );
    assert.equal(groups[0].label, 'GPT-4o');
    assert.deepEqual(
        groups[0].versions.map((model) => model.id),
        ['gpt-4o', 'gpt-4o-2024-08-06', 'gpt-4o-2024-05-13'],
    );
});

test('model search matches every word in the id or name', () => {
    const models = [
        { id: 'gpt-5', name: 'GPT-5' },
        { id: 'gpt-5-mini', name: 'GPT-5 mini' },
        { id: 'anthropic/claude-sonnet-4.5', name: 'Anthropic: Claude Sonnet 4.5' },
    ];
    assert.equal(logic.filterModels(models, '').length, 3);
    assert.deepEqual(
        logic.filterModels(models, 'gpt mini').map((m) => m.id),
        ['gpt-5-mini'],
    );
    assert.deepEqual(
        logic.filterModels(models, 'SONNET').map((m) => m.id),
        ['anthropic/claude-sonnet-4.5'],
    );
});

test('a group switches all its versions together and shows when only some are on', () => {
    const [group] = logic.modelGroups([{ id: 'gpt-4o' }, { id: 'gpt-4o-2024-08-06' }]);
    assert.equal(logic.groupState(group, []), 'off');
    assert.equal(logic.groupState(group, ['gpt-4o']), 'mixed');
    const all = logic.withGroup(['o3'], group, true);
    assert.deepEqual(all, ['o3', 'gpt-4o', 'gpt-4o-2024-08-06']);
    assert.equal(logic.groupState(group, all), 'on');
    assert.deepEqual(logic.withGroup(all, group, false), ['o3']);
    assert.deepEqual(logic.withModel(['o3'], 'gpt-5', true), ['o3', 'gpt-5']);
    assert.deepEqual(logic.withModel(['o3', 'gpt-5'], 'o3', false), ['gpt-5']);
});

test('the web search row says what agents can do with the chosen service', () => {
    const services = [
        { id: 'brave', name: 'Brave Search', key_hint: '' },
        { id: 'tavily', name: 'Tavily', key_hint: 'abcd' },
    ];
    assert.deepEqual(
        logic.webSearchOptions(services).map((option) => option.value),
        ['', 'brave', 'tavily'],
    );
    assert.match(logic.webSearchHelp('', services), /read web pages/);
    assert.match(logic.webSearchHelp('brave', services), /Paste your Brave Search key/);
    assert.match(logic.webSearchHelp('tavily', services), /search with Tavily/);
});

const kinds = [
    { id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true },
    { id: 'openrouter', name: 'OpenRouter', auth: 'bearer', api: 'open_ai' },
    { id: 'openai', name: 'OpenAI', auth: 'bearer', api: 'open_ai' },
    { id: 'ollama', name: 'Ollama', auth: 'none', api: 'open_ai' },
];
const provider = (overrides) => ({ id: 'p', kind: 'openrouter', name: 'OpenRouter', enabled: true, key_hint: 'abcd', models: [], available: [], ...overrides });

test('a provider card says whether it is off, missing a key, or how many models are on', () => {
    const kind = (id) => kinds.find((candidate) => candidate.id === id);
    assert.equal(logic.providerStatus(provider({ enabled: false }), kind('openrouter')).label, 'Off');
    assert.equal(logic.providerStatus(provider({ key_hint: '' }), kind('openrouter')).tone, 'warning');
    assert.equal(logic.providerStatus(provider({ kind: 'ollama', key_hint: '', models: ['a'] }), kind('ollama')).label, '1 model on');
    assert.equal(logic.providerStatus(provider({ models: ['a', 'b'] }), kind('openrouter')).label, '2 models on');
});

test('agents can choose Claude Code first, then every usable provider', () => {
    const providers = [
        provider({
            id: 'claude_code',
            kind: 'claude_code',
            name: 'Claude Code',
            key_hint: '',
            models: ['opus', 'sonnet', 'haiku'],
            available: [
                { id: 'opus', name: 'Opus' },
                { id: 'sonnet', name: 'Sonnet' },
                { id: 'haiku', name: 'Haiku' },
            ],
        }),
        provider({ id: 'or', models: ['openai/gpt-5'], available: [{ id: 'openai/gpt-5', name: 'OpenAI: GPT-5' }] }),
        provider({ id: 'nokey', key_hint: '', models: ['x'], available: [{ id: 'x' }] }),
        provider({ id: 'oa', kind: 'openai', name: 'OpenAI', models: ['gpt-5'], available: [{ id: 'gpt-5' }] }),
        provider({ id: 'off', enabled: false, models: ['x'], available: [{ id: 'x' }] }),
        provider({ id: 'local', kind: 'ollama', name: 'Ollama', key_hint: '', models: ['qwen3:8b'], available: [{ id: 'qwen3:8b', name: '' }] }),
        provider({ id: 'empty', models: [] }),
    ];
    const groups = logic.modelChoices(providers, kinds);
    assert.deepEqual(
        groups.map((group) => group.provider),
        ['claude_code', 'or', 'oa', 'local'],
    );
    assert.deepEqual(
        groups[0].options.map((option) => option.value),
        ['claude_code|', 'claude_code|opus', 'claude_code|sonnet', 'claude_code|haiku'],
    );
    assert.equal(groups[1].options[0].value, 'or|openai/gpt-5');

    assert.equal(logic.choiceLabel('or|openai/gpt-5', groups), 'OpenAI: GPT-5 · OpenRouter');
    assert.equal(logic.choiceLabel('local|qwen3:8b', groups), 'qwen3:8b · Ollama');
    assert.equal(logic.choiceLabel('claude_code|', groups), 'Claude Code default');
    assert.equal(logic.choiceLabel('claude_code|opus', groups), 'Opus · Claude Code');
    assert.equal(logic.choiceValue({ provider: '', model: 'opus' }), 'claude_code|opus', 'older settings mean Claude Code');
    assert.equal(logic.choiceLabel('oa|gpt-5', groups), 'gpt-5 · OpenAI');
    assert.equal(logic.choiceLabel('nokey|x', groups), null, 'a provider without its key is left out');
    assert.equal(logic.agentsCanUse({ id: 'gone', name: 'gone', auth: 'bearer', api: null }), false, 'an unknown kind can’t run agents');
});

test('an agent only offers the models that can continue its conversation', () => {
    const groups = [
        { provider: 'claude_code', options: [] },
        { provider: 'or', options: [] },
        { provider: 'local', options: [] },
    ];
    const providers = (runtime) => logic.choicesForRuntime(groups, runtime).map((group) => group.provider);
    assert.deepEqual(providers('claude_code'), ['claude_code']);
    assert.deepEqual(providers('engine'), ['or', 'local']);
    assert.deepEqual(providers(null), ['claude_code', 'or', 'local'], 'before the first reply, anything goes');
});

test('choices survive a round trip, including model ids with separators of their own', () => {
    for (const choice of [
        { provider: 'claude_code', model: '' },
        { provider: 'or', model: 'openai/gpt-5' },
        { provider: 'x', model: 'a|b' },
    ]) {
        assert.deepEqual(logic.parseChoice(logic.choiceValue(choice)), choice);
    }
});

test('every effort level explains itself and matches the backend', () => {
    assert.deepEqual(
        logic.efforts.map((effort) => effort.value),
        ['', 'low', 'medium', 'high', 'xhigh', 'max'],
    );
    for (const effort of logic.efforts) assert.ok(logic.effortHelp(effort.value).length > 30, effort.value);
});

test('reset times read naturally', () => {
    assert.equal(logic.formatResetIn(30), '1 min');
    assert.equal(logic.formatResetIn(12 * 60), '12 min');
    assert.equal(logic.formatResetIn(2 * 3600), '2 h');
    assert.equal(logic.formatResetIn(2 * 3600 + 14 * 60), '2 h 14 min');
    assert.equal(logic.formatResetIn(3 * 86400 + 4 * 3600), '3 d 4 h');
});

test('usage meters show each window, warn near the limit and restart after a reset', () => {
    const now = 1_000_000;
    assert.deepEqual(logic.usageMeters(null, now), []);

    const meters = logic.usageMeters(
        {
            session: { utilization: 0.274, resets_at: now + 2 * 3600, status: 'allowed' },
            weekly: { utilization: 0.8, resets_at: now + 3 * 86400, status: 'allowed' },
        },
        now,
    );
    assert.deepEqual(
        meters.map((meter) => [meter.label, meter.percent, meter.tone]),
        [
            ['Session', 27, 'ok'],
            ['Week', 80, 'warning'],
        ],
    );
    assert.equal(meters[0].resetText, 'Resets in 2 h');

    const [limited] = logic.usageMeters({ session: { utilization: 1, resets_at: now + 60, status: 'rejected' } }, now);
    assert.equal(limited.tone, 'error');

    const [reset] = logic.usageMeters({ session: { utilization: 0.9, resets_at: now - 1, status: 'allowed' } }, now);
    assert.deepEqual([reset.percent, reset.tone], [0, 'ok']);
});

test("Ollama's key is optional: only its cloud needs one", () => {
    const ollama = { auth: 'optional_bearer' };
    assert.equal(logic.needsKey(ollama), false);
    assert.equal(logic.takesKey(ollama), true);
    assert.equal(logic.needsKey({ auth: 'bearer' }), true);
    assert.equal(logic.takesKey({ auth: 'none' }), false);
});

test('right-click menus drop hidden items and stray separators', () => {
    const item = (label, extra = {}) => ({ label, run() {}, ...extra });
    const tidied = menu.tidy(['-', item('Open'), '-', '-', item('Hidden', { hidden: true }), '-', item('Copy'), '-']);
    assert.deepEqual(
        tidied.map((entry) => (entry === '-' ? '-' : entry.label)),
        ['Open', '-', 'Copy'],
    );
    assert.deepEqual(menu.tidy([item('Gone', { hidden: true }), '-']), []);
});

test('right-click sections are joined with one separator between them', () => {
    const item = (label) => ({ label, run() {} });
    const joined = menu.join([[item('Copy')], [], [item('Open'), '-'], [item('Delete')]]);
    assert.deepEqual(
        joined.map((entry) => (entry === '-' ? '-' : entry.label)),
        ['Copy', '-', 'Open', '-', 'Delete'],
    );
});

test('a right-click menu opens away from the window edges', () => {
    assert.deepEqual(menu.place(100, 100, 200, 150, 1000, 800), { left: 100, top: 100 });
    assert.deepEqual(menu.place(900, 100, 200, 150, 1000, 800), { left: 700, top: 100 }, 'flips left near the right edge');
    assert.deepEqual(menu.place(100, 750, 200, 150, 1000, 800), { left: 100, top: 644 }, 'moves up near the bottom');
});

test('the usage ring shows the session, in the most worrying tone of either window', () => {
    assert.equal(logic.usageRing([]), null);
    const meters = [
        { id: 'session', percent: 34, tone: 'ok' },
        { id: 'weekly', percent: 92, tone: 'error' },
    ];
    assert.deepEqual(logic.usageRing(meters), { percent: 34, tone: 'error' });
    assert.deepEqual(logic.usageRing([{ id: 'weekly', percent: 80, tone: 'warning' }]), { percent: 80, tone: 'warning' });
});

test('the spending limit offers a few amounts and says what each does', () => {
    assert.deepEqual(
        logic.agentBudgets.map((option) => option.label),
        ['No limit', '$1', '$5', '$20', '$50'],
    );
    assert.match(logic.agentBudgetHelp('5'), /spent \$5/);
    assert.match(logic.agentBudgetHelp(''), /what their work takes/);
});

test('a template shows as one short line of its prompt', () => {
    assert.equal(logic.templatePreview('Upgrade the\n  dependencies.'), 'Upgrade the dependencies.');
    assert.equal(logic.templatePreview('x'.repeat(200)).length, 90);
});
