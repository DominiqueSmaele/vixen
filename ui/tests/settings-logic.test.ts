import { readFileSync } from 'node:fs';
import { expect, test } from 'vitest';
import type { MenuItem } from '../context-menu.ts';
import { ContextMenu as menu } from '../context-menu.ts';
import type { BrowserStatus } from '../rust/BrowserStatus.ts';
import type { ClientStatus } from '../rust/ClientStatus.ts';
import type { CliView } from '../rust/CliView.ts';
import type { Provider } from '../rust/Provider.ts';
import type { Runtime } from '../rust/Runtime.ts';
import type { ChoiceGroup, Meter } from '../settings-logic.ts';
import { sendKeys } from '../sending-logic.ts';
import * as logic from '../settings-logic.ts';
import { codingTool, kind, model, project, provider, searchService } from './fixtures.ts';

test('badges hide at zero and cap at 99+', () => {
    expect(logic.badgeText(0)).toBe('');
    expect(logic.badgeText(undefined)).toBe('');
    expect(logic.badgeText(7)).toBe('7');
    expect(logic.badgeText(99)).toBe('99');
    expect(logic.badgeText(120)).toBe('99+');
});

test('smtp status covers running, failed and starting', () => {
    expect(logic.smtpStatus({ running: true, port: 2525, error: null })).toStrictEqual({ tone: 'ok', label: 'Catching mail on 127.0.0.1:2525', detail: '' });

    const failed = logic.smtpStatus({ running: false, port: 2525, error: 'Port 2525 is already in use.' });
    expect(failed.tone).toBe('error');
    expect(failed.detail).toBe('Port 2525 is already in use.');

    expect(logic.smtpStatus(null).tone).toBe('pending');
});

test('an empty sound reads as None', () => {
    expect(logic.soundLabel('')).toBe('None');
    expect(logic.soundLabel('Glass')).toBe('Glass');
});

test('every permission mode explains itself', () => {
    for (const mode of logic.permissionModes) expect(logic.permissionHelp(mode.value).length > 10, mode.value).toBeTruthy();
    expect(logic.permissionHelp('bypassPermissions')).toBe('');
});

test('changing a preference returns a copy and refuses unknown keys', () => {
    const preferences = { model: '', banners: true };
    const changed = logic.withPreference(preferences, 'model', 'opus');
    expect(changed).toStrictEqual({ model: 'opus', banners: true });
    expect(preferences.model, 'original untouched').toBe('');
    expect(() => logic.withPreference(preferences, 'nope', 1)).toThrow();
});

test('ports must be whole numbers between 1024 and 65535', () => {
    expect(logic.parsePort('2525')).toBe(2525);
    expect(logic.parsePort(' 65535 ')).toBe(65535);
    for (const bad of ['', '25', '1023', '65536', '25.5', 'abc', null]) expect(logic.parsePort(bad), String(bad)).toBe(null);
});

test('the option lists match what the backend accepts', () => {
    expect(logic.appearances.map((o) => o.value)).toStrictEqual(['system', 'light', 'dark']);
    expect(logic.terminalPositions.map((o) => o.value)).toStrictEqual(['side', 'bottom']);
    expect(logic.permissionModes.map((o) => o.value)).toStrictEqual(['plan', 'auto', 'acceptEdits', 'default', 'allowAll']);
    expect(logic.claudeCodeTools.map((o) => o.value)).toStrictEqual(['own', 'vixen']);
});

test('each choice of Claude Code tools explains itself, and settings without one read as Vixen’s', () => {
    expect(logic.claudeCodeToolsHelp('vixen')).toMatch(/Vixen’s tools/);
    expect(logic.claudeCodeToolsHelp('own')).toMatch(/own tools/);
    expect(logic.claudeCodeToolsHelp(undefined)).toBe(logic.claudeCodeToolsHelp('vixen'));
});

test('an unknown settings section falls back to the first one', () => {
    expect(logic.sectionOrDefault('providers')).toBe('providers');
    expect(logic.sectionOrDefault('schedules'), 'schedules have a section of their own').toBe('schedules');
    expect(logic.sectionOrDefault('nope')).toBe('general');
    expect(logic.sectionOrDefault(null)).toBe('general');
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
    for (const [id, base] of Object.entries(cases)) expect(logic.baseModelId(id), id).toBe(base);
});

test('models are grouped with the alias first and newer versions next', () => {
    const groups = logic.modelGroups([model('gpt-4o-2024-05-13'), model('o3'), model('gpt-4o', 'GPT-4o'), model('gpt-4o-2024-08-06')]);
    expect(groups.map((group) => group.base)).toStrictEqual(['gpt-4o', 'o3']);
    expect(groups[0]?.label).toBe('GPT-4o');
    expect(groups[0]?.versions.map((model) => model.id)).toStrictEqual(['gpt-4o', 'gpt-4o-2024-08-06', 'gpt-4o-2024-05-13']);
});

test('model search matches every word in the id or name', () => {
    const models = [model('gpt-5', 'GPT-5'), model('gpt-5-mini', 'GPT-5 mini'), model('anthropic/claude-sonnet-4.5', 'Anthropic: Claude Sonnet 4.5')];
    expect(logic.filterModels(models, '').length).toBe(3);
    expect(logic.filterModels(models, 'gpt mini').map((m) => m.id)).toStrictEqual(['gpt-5-mini']);
    expect(logic.filterModels(models, 'SONNET').map((m) => m.id)).toStrictEqual(['anthropic/claude-sonnet-4.5']);
});

test('a group switches all its versions together and shows when only some are on', () => {
    const [group] = logic.modelGroups([model('gpt-4o'), model('gpt-4o-2024-08-06')]);
    if (!group) throw new Error('The two versions should make one group.');
    expect(logic.groupState(group, [])).toBe('off');
    expect(logic.groupState(group, ['gpt-4o'])).toBe('mixed');
    const all = logic.withGroup(['o3'], group, true);
    expect(all).toStrictEqual(['o3', 'gpt-4o', 'gpt-4o-2024-08-06']);
    expect(logic.groupState(group, all)).toBe('on');
    expect(logic.withGroup(all, group, false)).toStrictEqual(['o3']);
    expect(logic.withModel(['o3'], 'gpt-5', true)).toStrictEqual(['o3', 'gpt-5']);
    expect(logic.withModel(['o3', 'gpt-5'], 'o3', false)).toStrictEqual(['gpt-5']);
});

test('the web search row says what agents can do with the chosen service', () => {
    const services = [searchService('brave', 'Brave Search'), searchService('tavily', 'Tavily', 'abcd')];
    expect(logic.webSearchOptions(services).map((option) => option.value)).toStrictEqual(['', 'brave', 'tavily']);
    expect(logic.webSearchOptions(services)[0]?.label, 'agents may search without a service, so it isn’t off').toBe('Agent’s own');
    expect(logic.webSearchHelp('', services)).toMatch(/Claude Code searches by itself.*may need a service/);
    expect(logic.webSearchHelp('brave', services)).toMatch(/Paste your Brave Search key.*their own search/);
    expect(logic.webSearchHelp('tavily', services)).toMatch(/on Vixen’s tools search with Tavily/);
});

test('the browser row says what is happening and offers the one button that makes sense', () => {
    const status = (fields: Partial<BrowserStatus>): BrowserStatus => ({ version: null, downloading: null, error: null, ...fields });
    expect(logic.browserHelp(status({}))).toMatch(/on first use/);
    expect(logic.browserAction(status({}))).toStrictEqual({ action: 'install', label: 'Download' });
    expect(logic.browserHelp(status({ downloading: 42 }))).toBe('Downloading… 42%');
    expect(logic.browserAction(status({ downloading: 0 }))).toBeNull();
    expect(logic.browserHelp(status({ error: 'The browser download stopped.' }))).toBe('The browser download stopped.');
    expect(logic.browserHelp(status({ version: '159.0.8154.107' }))).toBe('Headless Chrome 159.0.8154.107.');
    expect(logic.browserAction(status({ version: '159.0.8154.107' }))).toStrictEqual({ action: 'remove', label: 'Remove' });
});

const kinds = [
    kind({ id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true }),
    kind({ id: 'openrouter', name: 'OpenRouter', auth: 'bearer', api: 'open_ai' }),
    kind({ id: 'openai', name: 'OpenAI', auth: 'bearer', api: 'open_ai' }),
    kind({ id: 'ollama', name: 'Ollama', auth: 'none', api: 'open_ai' }),
];

test('a provider card says whether it is off, missing a key, or how many models are on', () => {
    const status = (fields: Partial<Provider>) => {
        const shown = provider(fields);
        return logic.providerStatus(shown, logic.kindOf(shown, kinds));
    };
    expect(status({ enabled: false }).label).toBe('Off');
    expect(status({ key_hint: '' }).tone).toBe('warning');
    expect(status({ kind: 'ollama', key_hint: '', models: ['a'] }).label).toBe('1 model on');
    expect(status({ models: ['a', 'b'] }).label).toBe('2 models on');
});

test('agents can choose Claude Code first, then every usable provider', () => {
    const providers = [
        provider({
            id: 'claude_code',
            kind: 'claude_code',
            name: 'Claude Code',
            key_hint: '',
            models: ['opus', 'sonnet', 'haiku'],
            available: [model('opus', 'Opus'), model('sonnet', 'Sonnet'), model('haiku', 'Haiku')],
        }),
        provider({ id: 'or', models: ['openai/gpt-5'], available: [model('openai/gpt-5', 'OpenAI: GPT-5')] }),
        provider({ id: 'nokey', key_hint: '', models: ['x'], available: [model('x')] }),
        provider({ id: 'oa', kind: 'openai', name: 'OpenAI', models: ['gpt-5'], available: [model('gpt-5')] }),
        provider({ id: 'off', enabled: false, models: ['x'], available: [model('x')] }),
        provider({ id: 'local', kind: 'ollama', name: 'Ollama', key_hint: '', models: ['qwen3:8b'], available: [model('qwen3:8b')] }),
        provider({ id: 'empty', models: [] }),
    ];
    const groups = logic.modelChoices(providers, kinds);
    expect(groups.map((group) => group.provider)).toStrictEqual(['claude_code', 'or', 'oa', 'local']);
    expect(groups[0]?.options.map((option) => option.value)).toStrictEqual(['claude_code|', 'claude_code|opus', 'claude_code|sonnet', 'claude_code|haiku']);
    expect(groups[1]?.options[0]?.value).toBe('or|openai/gpt-5');

    expect(logic.choiceLabel('or|openai/gpt-5', groups)).toBe('OpenAI: GPT-5 · OpenRouter');
    expect(logic.choiceLabel('local|qwen3:8b', groups)).toBe('qwen3:8b · Ollama');
    expect(logic.choiceLabel('claude_code|', groups)).toBe('Claude Code default');
    expect(logic.choiceLabel('claude_code|opus', groups)).toBe('Opus · Claude Code');
    expect(logic.choiceValue({ provider: '', model: 'opus' }), 'older settings mean Claude Code').toBe('claude_code|opus');
    expect(logic.choiceLabel('oa|gpt-5', groups)).toBe('gpt-5 · OpenAI');
    expect(logic.choiceLabel('nokey|x', groups), 'a provider without its key is left out').toBe(null);
    expect(logic.agentsCanUse(logic.kindOf(provider({ kind: 'gone' }), kinds)), 'an unknown kind can’t run agents').toBe(false);
});

test('Gemini is offered beside Codex only when it is installed too', () => {
    const withClis = [
        ...kinds,
        kind({ id: 'codex', name: 'Codex', auth: 'none', api: 'codex', builtin: true }),
        kind({ id: 'gemini_cli', name: 'Gemini', auth: 'none', api: 'gemini_cli', builtin: true }),
    ];
    const providers = [
        provider({ id: 'claude_code', kind: 'claude_code', name: 'Claude Code', key_hint: '', models: ['opus'], available: [model('opus', 'Opus')] }),
        provider({ id: 'codex', kind: 'codex', name: 'Codex', key_hint: '', models: ['gpt-6.3-astra'], available: [model('gpt-6.3-astra')] }),
        provider({ id: 'gemini_cli', kind: 'gemini_cli', name: 'Gemini', key_hint: '', models: ['gemini-2.5-pro'], available: [model('gemini-2.5-pro', 'Gemini 2.5 Pro')] }),
    ];
    const cli = (provider: string, path: string | null) => ({ provider, name: provider, path, help: '' });
    const offered = (clis: CliView[]) => logic.modelChoices(providers, withClis, clis).map((group) => group.provider);
    expect(offered([cli('codex', '/bin/codex'), cli('gemini_cli', null)])).toStrictEqual(['claude_code', 'codex']);
    expect(offered([cli('codex', null), cli('gemini_cli', '/bin/gemini')])).toStrictEqual(['claude_code', 'gemini_cli']);
    const groups = logic.modelChoices(providers, withClis, [cli('gemini_cli', '/bin/gemini')]);
    expect(logic.choiceLabel('gemini_cli|', groups)).toBe('Gemini default');
    expect(logic.choiceName('gemini_cli|gemini-2.5-pro', groups, [])).toBe('Gemini 2.5 Pro');
});

test('Codex is offered with its own default once the login shell finds it', () => {
    const withCodex = [...kinds, kind({ id: 'codex', name: 'Codex', auth: 'none', api: 'codex', builtin: true })];
    const providers = [
        provider({ id: 'claude_code', kind: 'claude_code', name: 'Claude Code', key_hint: '', models: ['opus'], available: [model('opus', 'Opus')] }),
        provider({ id: 'codex', kind: 'codex', name: 'Codex', key_hint: '', models: ['gpt-6.3-astra'], available: [model('gpt-6.3-astra', 'GPT-6.3-Astra')] }),
    ];
    const found = (path: string | null) => [{ provider: 'codex', name: 'Codex', path, help: '' }];

    expect(
        logic.modelChoices(providers, withCodex).map((group) => group.provider),
        'not until Vixen knows it is installed',
    ).toStrictEqual(['claude_code']);
    expect(
        logic.modelChoices(providers, withCodex, found(null)).map((group) => group.provider),
        'not when it isn’t installed',
    ).toStrictEqual(['claude_code']);
    const groups = logic.modelChoices(providers, withCodex, found('/opt/homebrew/bin/codex'));
    expect(groups.map((group) => group.provider)).toStrictEqual(['claude_code', 'codex']);
    expect(groups[1]?.options.map((option) => option.value)).toStrictEqual(['codex|', 'codex|gpt-6.3-astra']);
    expect(logic.choiceLabel('codex|', groups)).toBe('Codex default');
    expect(logic.choiceLabel('codex|gpt-6.3-astra', groups)).toBe('GPT-6.3-Astra · Codex');
    expect(logic.choiceName('codex|', groups, [])).toBe('Default');
    expect(logic.choiceKind('codex|', groups)).toBe('codex');
});

test('the model picker shortens Claude names and says which version an alias last ran on', () => {
    expect(logic.shortModelName('claude-opus-5-5')).toBe('Opus 5.5');
    expect(logic.shortModelName('claude-opus-4-5-20251101')).toBe('Opus 4.5');
    expect(logic.shortModelName('claude-sonnet-4-20250514')).toBe('Sonnet 4');
    expect(logic.shortModelName('claude-3-5-haiku-20241022')).toBe('Haiku 3.5');
    expect(logic.shortModelName('anthropic/claude-haiku-5.5')).toBe('Haiku 5.5');
    expect(logic.shortModelName('claude-opus-5-5[1m]')).toBe('Opus 5.5');
    expect(logic.shortModelName('Claude Fable 5.2')).toBe('Fable 5.2');
    expect(logic.shortModelName('Gemini Flash Latest')).toBe('Gemini Flash Latest');
    expect(logic.shortModelName('OpenAI: GPT-5')).toBe('OpenAI: GPT-5');

    const groups: ChoiceGroup[] = [
        {
            provider: 'claude_code',
            kind: 'claude_code',
            label: 'Claude Code',
            builtin: true,
            options: [
                { value: 'claude_code|', label: 'Default', model: '' },
                { value: 'claude_code|opus', label: 'Opus', model: 'opus' },
            ],
        },
        {
            provider: 'g',
            kind: 'google',
            label: 'Google',
            builtin: false,
            options: [{ value: 'g|gemini-flash-latest', label: 'Gemini Flash Latest', model: 'gemini-flash-latest' }],
        },
    ];
    const runs = [
        { value: 'claude_code|opus', model: 'claude-opus-4-5', at: '2026-11-01T10:00:00Z' },
        { value: 'claude_code|opus', model: 'claude-opus-5-5', at: '2026-12-16T10:00:00Z' },
        { value: 'claude_code|opus', model: null, at: '2026-12-17T10:00:00Z' },
    ];
    expect(logic.choiceName('claude_code|opus', groups, runs), 'the latest run that said').toBe('Opus 5.5');
    expect(logic.choiceName('claude_code|opus', groups, []), 'before any run, the alias').toBe('Opus');
    expect(logic.choiceName('claude_code|', groups, [])).toBe('Default');
    expect(logic.choiceName('g|gemini-flash-latest', groups, runs)).toBe('Gemini Flash Latest');
    expect(logic.choiceName('gone|x', groups, runs)).toBe(null);
    expect(logic.choiceKind('g|gemini-flash-latest', groups)).toBe('google');
});

test('Claude Code’s aliases follow the newest version, and its versions and other providers’ models don’t', () => {
    const group = (provider: string): ChoiceGroup => ({ provider, kind: provider, label: provider, builtin: true, options: [] });
    const follows = (provider: string, id: string) => logic.followsNewest(group(provider), { value: `${provider}|${id}`, label: id, model: id });
    expect(follows('claude_code', 'opus')).toBe(true);
    expect(follows('claude_code', 'claude-opus-5-5')).toBe(false);
    expect(follows('claude_code', ''), 'Claude Code’s own default').toBe(false);
    expect(follows('mistral', 'codestral')).toBe(false);
});

test('an agent only offers the models that can continue its conversation', () => {
    const groups: ChoiceGroup[] = [
        { provider: 'claude_code', kind: 'claude_code', label: 'Claude Code', builtin: true, options: [] },
        { provider: 'codex', kind: 'codex', label: 'Codex', builtin: true, options: [] },
        { provider: 'gemini_cli', kind: 'gemini_cli', label: 'Gemini', builtin: true, options: [] },
        { provider: 'or', kind: 'openrouter', label: 'OpenRouter', builtin: false, options: [] },
        { provider: 'local', kind: 'ollama', label: 'Ollama', builtin: false, options: [] },
    ];
    const providers = (runtime: Runtime | null) => logic.choicesForRuntime(groups, runtime).map((group) => group.provider);
    expect(providers('claude_code')).toStrictEqual(['claude_code']);
    expect(providers('codex')).toStrictEqual(['codex']);
    expect(providers('gemini')).toStrictEqual(['gemini_cli']);
    expect(providers('engine')).toStrictEqual(['or', 'local']);
    expect(providers(null), 'before the first reply, anything goes').toStrictEqual(['claude_code', 'codex', 'gemini_cli', 'or', 'local']);
});

test('choices survive a round trip, including model ids with separators of their own', () => {
    for (const choice of [
        { provider: 'claude_code', model: '' },
        { provider: 'or', model: 'openai/gpt-5' },
        { provider: 'x', model: 'a|b' },
    ]) {
        expect(logic.parseChoice(logic.choiceValue(choice))).toStrictEqual(choice);
    }
});

test('every effort level explains itself and matches the backend', () => {
    expect(logic.efforts.map((effort) => effort.value)).toStrictEqual(['', 'low', 'medium', 'high', 'xhigh', 'max']);
    for (const effort of logic.efforts) expect(logic.effortHelp(effort.value).length > 10, effort.value).toBeTruthy();
});

test('reset times read naturally', () => {
    expect(logic.formatResetIn(30)).toBe('1 min');
    expect(logic.formatResetIn(12 * 60)).toBe('12 min');
    expect(logic.formatResetIn(2 * 3600)).toBe('2 h');
    expect(logic.formatResetIn(2 * 3600 + 14 * 60)).toBe('2 h 14 min');
    expect(logic.formatResetIn(3 * 86400 + 4 * 3600)).toBe('3 d 4 h');
});

test('usage meters show each window, warn near the limit and restart after a reset', () => {
    const now = 1_000_000;
    expect(logic.usageMeters(null, now)).toStrictEqual([]);

    const meters = logic.usageMeters(
        {
            session: { utilization: 0.274, resets_at: now + 2 * 3600, status: 'allowed' },
            weekly: { utilization: 0.8, resets_at: now + 3 * 86400, status: 'allowed' },
        },
        now,
    );
    expect(meters.map((meter) => [meter.label, meter.percent, meter.tone])).toStrictEqual([
        ['Session', 27, 'ok'],
        ['Week', 80, 'warning'],
    ]);
    expect(meters[0].resetText).toBe('resets in 2 h');

    const [limited] = logic.usageMeters({ session: { utilization: 1, resets_at: now + 60, status: 'rejected' }, weekly: null }, now);
    expect(limited.tone).toBe('error');

    const [reset] = logic.usageMeters({ session: { utilization: 0.9, resets_at: now - 1, status: 'allowed' }, weekly: null }, now);
    expect([reset.percent, reset.tone, reset.resetText]).toStrictEqual([0, 'ok', 'just reset']);
});

test("Ollama's key is optional: only its cloud needs one", () => {
    const ollama = { auth: 'optional_bearer' } as const;
    expect(logic.needsKey(ollama)).toBe(false);
    expect(logic.takesKey(ollama)).toBe(true);
    expect(logic.needsKey({ auth: 'bearer' })).toBe(true);
    expect(logic.takesKey({ auth: 'none' })).toBe(false);
});

test('right-click menus drop hidden items and stray separators', () => {
    const item = (label: string, extra: Partial<MenuItem> = {}): MenuItem => ({ label, run() {}, ...extra });
    const tidied = menu.tidy(['-', item('Open'), '-', '-', item('Hidden', { hidden: true }), '-', item('Copy'), '-']);
    expect(tidied.map((entry) => (entry === '-' ? '-' : entry.label))).toStrictEqual(['Open', '-', 'Copy']);
    expect(menu.tidy([item('Gone', { hidden: true }), '-'])).toStrictEqual([]);
});

test('a note in a menu stays, and is dropped like an item when hidden', () => {
    const note = { label: 'Templates are prompts you reuse.', note: true } as const;
    expect(menu.tidy([note, '-', { label: 'Save', run() {} }]).length).toBe(3);
    expect(menu.tidy([{ ...note, hidden: true }, '-', { label: 'Save', run() {} }]).map((entry) => (entry === '-' ? '-' : entry.label))).toStrictEqual(['Save']);
});

test('right-click sections are joined with one separator between them', () => {
    const item = (label: string): MenuItem => ({ label, run() {} });
    const joined = menu.join([[item('Copy')], [], [item('Open'), '-'], [item('Delete')]]);
    expect(joined.map((entry) => (entry === '-' ? '-' : entry.label))).toStrictEqual(['Copy', '-', 'Open', '-', 'Delete']);
});

test('a right-click menu opens away from the window edges', () => {
    expect(menu.place(100, 100, 200, 150, 1000, 800)).toStrictEqual({ left: 100, top: 100 });
    expect(menu.place(900, 100, 200, 150, 1000, 800), 'flips left near the right edge').toStrictEqual({ left: 700, top: 100 });
    expect(menu.place(100, 750, 200, 150, 1000, 800), 'moves up near the bottom').toStrictEqual({ left: 100, top: 644 });
});

test('the usage ring shows the session, in the most worrying tone of either window', () => {
    expect(logic.usageRing([])).toBe(null);
    const meters: Pick<Meter, 'id' | 'percent' | 'tone'>[] = [
        { id: 'session', percent: 34, tone: 'ok' },
        { id: 'weekly', percent: 92, tone: 'error' },
    ];
    expect(logic.usageRing(meters)).toStrictEqual({ percent: 34, tone: 'error' });
    expect(logic.usageRing([{ id: 'weekly', percent: 80, tone: 'warning' }])).toStrictEqual({ percent: 80, tone: 'warning' });
});

test('the spending limit offers a few amounts and says what each does', () => {
    expect(logic.agentBudgets('5').map((option) => option.label)).toStrictEqual(['No limit', '$1', '$5', '$20', '$50', 'Custom…']);
    expect(
        logic.agentBudgets('7.50').map((option) => option.label),
        'the user’s own is in its place',
    ).toStrictEqual(['No limit', '$1', '$5', '$7.50', '$20', '$50', 'Custom…']);
    expect(logic.agentBudgetHelp('5')).toBe('Stops at $5 and asks to go on.');
    expect(logic.agentBudgetHelp('')).toBe('No limit.');
});

test('a spending limit of the user’s own is read as people type it, and saved one way', () => {
    const typed = { '7.5': '7.50', '7,50': '7.50', ' $12 ': '12', '$ 0.01': '0.01', '5.00': '5', '007': '7', '1000': '1000' };
    for (const [text, amount] of Object.entries(typed)) expect(logic.parseBudget(text), text).toBe(amount);
});

test('no spending limit is taken that is zero, negative, not a number, finer than a cent or absurd', () => {
    for (const text of ['', '0', '0.00', '-5', 'Infinity', 'NaN', '1e3', '0x10', '1,000', '0.001', '1000.01', '999999999', '5 dollars', '.', '5.', '٥']) {
        expect(logic.parseBudget(text), text).toBeNull();
    }
});

test('keeping fewer mails or webhooks says how many go', () => {
    expect(logic.keepFewerQuestion('mails', 1200, '1000')).toStrictEqual({
        title: 'Delete 1,200 mails?',
        text: 'Vixen keeps the newest 1,000 and deletes the 1,200 oldest now. This can’t be undone.',
        button: 'Delete 1,200 Mails',
    });
    expect(logic.keepFewerQuestion('webhooks', 1, '100')).toMatchObject({ title: 'Delete 1 webhook?', button: 'Delete 1 Webhook' });
});

test('Settings offers the numbers Rust takes', () => {
    const rust = readFileSync(new URL('../../src-tauri/src/config.rs', import.meta.url), 'utf8');
    const list = (name: string) => [...(new RegExp(`const ${name}: [^=]*= &?\\[([^\\]]*)\\]`).exec(rust)?.[1] ?? '').matchAll(/"([^"]*)"/g)].map((match) => match[1]);
    const values = (options: { value: string }[]) => options.map((option) => option.value);
    expect(values(logic.reviewRounds)).toStrictEqual(list('REVIEW_ROUNDS'));
    expect(values(logic.checksAtOnce)).toStrictEqual(list('CHECKS_AT_ONCE'));
    expect(values(logic.scriptTimeouts)).toStrictEqual(list('SCRIPT_TIMEOUTS'));
    expect(values(logic.keptChoices)).toStrictEqual(list('KEPT'));
    expect(values(sendKeys)).toStrictEqual(list('SEND_WITH'));
});

test('subagents run on the model their agent picks, or on its own, as the user chooses', () => {
    expect(logic.subagentModels.map((option) => option.value)).toStrictEqual(['', 'same']);
    expect(logic.subagentModelHelp('')).toMatch(/picks/);
    expect(logic.subagentModelHelp('same')).toMatch(/agent’s model/);
});

test('reviewers run on the task’s model unless another is picked, and one that can’t run now says so', () => {
    const groups = [{ provider: 'codex', kind: 'codex', label: 'Codex', builtin: true, options: [{ value: 'codex|gpt', label: 'GPT', model: 'gpt' }] }];
    expect(logic.reviewerChoices(groups).flatMap((group) => group.options.map((option) => option.value))).toStrictEqual(['', 'codex|gpt']);
    expect(logic.reviewerLabel(null, groups)).toBe('Same as the task');
    expect(logic.reviewerLabel({ provider: 'codex', model: 'gpt' }, groups)).toBe('GPT · Codex');
    expect(logic.reviewerLabel({ provider: 'gone', model: 'gpt' }, groups)).toBe('gpt (unavailable)');
    for (const reviewer of [null, { provider: 'codex', model: 'gpt' }, { provider: 'codex', model: '' }]) {
        expect(logic.parseReviewer(logic.reviewerValue(reviewer))).toStrictEqual(reviewer);
    }
});

test('a template shows as one short line of its prompt', () => {
    expect(logic.templatePreview('Upgrade the\n  dependencies.')).toBe('Upgrade the dependencies.');
    expect(logic.templatePreview('x'.repeat(200)).length).toBe(90);
});

test('the outgoing server picks the usual port unless one was typed and says how it sends', () => {
    expect([logic.relayPort('tls', null), logic.relayPort('starttls', 465), logic.relayPort('tls', 2587)]).toStrictEqual([465, 587, 2587]);
    const relay = { host: '', port: 0, security: '', username: '', from: '', last_to: '' };
    expect(logic.relayHelp(relay, false)).toContain('Add a mail server');
    const gmail = { ...relay, host: 'smtp.gmail.com', port: 587, security: 'starttls', username: 'me@gmail.com' };
    expect(logic.relayHelp(gmail, true)).toBe('Sends through smtp.gmail.com:587 with STARTTLS as me@gmail.com.');
    expect(logic.relayHelp(gmail, false)).toBe('Sends through smtp.gmail.com:587 with STARTTLS as me@gmail.com, with no password saved.');
    expect(logic.relayHelp({ ...gmail, security: 'none', username: '' }, false)).toBe('Sends through smtp.gmail.com:587 without encryption.');
});

test('only a real view is shown, so a button without one never empties the window', () => {
    for (const view of ['agents', 'mail', 'services', 'settings']) expect(logic.isView(view)).toBe(true);
    expect(logic.isView('')).toBe(false);
    expect(logic.isView(undefined)).toBe(false);
    expect(logic.isView('usage')).toBe(false);
});

test('effort grows a level at a time from the model’s own choice to Max', () => {
    expect(['', 'low', 'medium', 'high', 'xhigh', 'max', 'unknown'].map(logic.effortLevel)).toEqual([0, 1, 2, 3, 4, 5, 0]);
});

test('storage names each task by its project, says what a folder no task here owns is, and offers to delete only leftovers', () => {
    const sizes = [
        { id: 'a', title: 'Fix the cart', project_id: 'shop', path: '/w/shop/fix-the-cart', archived: false, bytes: 3000, kept_by: null },
        { id: null, title: 'old-task', project_id: null, path: '/w/shop/old-task', archived: false, bytes: 2000, kept_by: null },
        { id: null, title: 'Try the header', project_id: null, path: '/w/shop/try-the-header', archived: false, bytes: 1500, kept_by: "Vixen's debug build" },
        { id: 'b', title: 'Earlier work', project_id: 'shop', path: '/w/shop/earlier', archived: true, bytes: 1000, kept_by: null },
    ];
    const { rows, total } = logic.storageRows(sizes, [project({ id: 'shop', name: 'shop' })]);
    expect(total).toBe(7500);
    expect(rows.map((row) => [row.title, row.detail, row.reveal, row.leftover])).toEqual([
        ['Fix the cart', 'shop', { id: 'a' }, null],
        ['old-task', 'Left by a deleted task, with uncommitted changes', { path: '/w/shop/old-task' }, '/w/shop/old-task'],
        ['Try the header', "A task in Vixen's debug build", { path: '/w/shop/try-the-header' }, null],
        ['Earlier work', 'shop · Archived: screenshots only', null, null],
    ]);
    expect(logic.CLEAN_UP_DAYS).toBe(30);
});

test('archived tasks are never deleted by themselves unless an age is picked', () => {
    expect(logic.deleteArchivedAfter[0]).toEqual({ value: '', label: 'Never' });
    expect(logic.deleteArchivedAfter.map((option) => option.value)).toEqual(['', '7', '14', '30', '60', '90']);
    expect(['', '7', '90'].map(logic.cleanUpDays), 'the button uses thirty days while it’s Never').toEqual([30, 7, 90]);
});

test('only turning deletion on or picking a shorter age asks first', () => {
    expect(logic.deletesSooner('', '90')).toBe(true);
    expect(logic.deletesSooner('30', '7')).toBe(true);
    expect(logic.deletesSooner('7', '14'), 'compared as numbers').toBe(false);
    expect(logic.deletesSooner('30', '30')).toBe(false);
    expect(logic.deletesSooner('30', '')).toBe(false);
});

test('the question says how many tasks go now, and how many are kept', () => {
    const kept = { id: 'a', title: 'A', why: 'Its commits aren’t in main or on the remote.' };
    expect(logic.deleteArchivedQuestion({ deletes: 2, kept: [kept] }, '14')).toEqual({
        title: 'Delete archived tasks after 14 days?',
        text: "This deletes 2 archived tasks now, with their branches and conversations. This can't be undone. 1 older task is kept, and Storage says why.",
    });
    expect(logic.deleteArchivedQuestion({ deletes: 1, kept: [] }, '7').text).toBe("This deletes 1 archived task now, with its branch and conversation. This can't be undone.");
    expect(logic.deleteArchivedQuestion({ deletes: 0, kept: [] }, '7').text).toContain('deletes no task now');
    expect([logic.cleanedUpText(1), logic.cleanedUpText(3)]).toEqual(['Deleted 1 archived task.', 'Deleted 3 archived tasks.']);
});

test('the week’s spending lists the costliest projects, by the names the user knows', () => {
    const spending = {
        since: '2026-12-12',
        total_usd: 4,
        projects: [
            { id: 'shop', cost_usd: 3 },
            { id: 'gone', cost_usd: 1 },
        ],
        providers: [{ id: 'claude_code', cost_usd: 4 }],
        code_map: { tokens: 0, cost_usd: 0 },
    };
    const summary = logic.spendingSummary(spending, { shop: 'Shop' });
    expect(summary).toEqual({
        total: '$4.00',
        projects: [
            { id: 'shop', label: 'Shop', cost: '$3.00' },
            { id: 'gone', label: 'gone', cost: '$1.00' },
        ],
        moreProjects: 0,
    });
    expect(logic.spendingSummary({ ...spending, total_usd: 0, projects: [], providers: [] }, {}), 'nothing spent shows nothing').toBeNull();
    expect(logic.spendingSummary(null, {})).toBeNull();
});

test('the week’s spending lists only a few projects, and counts the rest', () => {
    const projects = ['a', 'b', 'c', 'd', 'e'].map((id, index) => ({ id, cost_usd: 5 - index }));
    const summary = logic.spendingSummary({ since: '2026-12-12', total_usd: 15, projects, providers: [], code_map: { tokens: 0, cost_usd: 0 } }, {});
    expect(summary?.projects.map((row) => row.id)).toStrictEqual(['a', 'b', 'c']);
    expect(summary?.moreProjects).toBe(2);
    expect(logic.CARD_PROJECTS).toBe(3);
});

test('the phone row says how to set it up, where it sends, and why the last one didn’t arrive', () => {
    const none = { hint: '', error: '' };
    expect(logic.phoneHelp('', none)).toBe('Also notify about tasks on your phone with ntfy or Pushover.');
    expect(logic.phoneHelp('ntfy', none)).toContain('hard-to-guess topic');
    expect(logic.phoneHelp('pushover', none)).toContain('pushover.net');
    expect(logic.phoneHelp('ntfy', { hint: 'ntfy.sh/…x7Q', error: '' })).toBe('Sends to ntfy.sh/…x7Q.');
    expect(logic.phoneHelp('ntfy', { hint: 'ntfy.sh/…x7Q', error: 'Couldn’t reach ntfy.' })).toBe('The last one didn’t arrive: Couldn’t reach ntfy.');
});

test('the phone row shows the chosen service’s own address and error, not the other one’s', () => {
    const view = { ntfy: { hint: 'ntfy.sh/…x7Q', error: 'Couldn’t reach ntfy.' }, pushover: { hint: '', error: '' } };
    expect(logic.phoneServiceOf(view, 'ntfy')).toEqual(view.ntfy);
    expect(logic.phoneServiceOf(view, 'pushover')).toEqual(view.pushover);
    expect(logic.phoneServiceOf(view, '')).toEqual({ hint: '', error: '' });
    expect(logic.phoneHelp('pushover', logic.phoneServiceOf(view, 'pushover'))).toContain('pushover.net');
});

test('what being away means follows the time picked for it', () => {
    expect(logic.phoneAwayAfter.map((option) => option.value)).toEqual(['1', '2', '5', '10', '15', '30']);
    expect(logic.phoneAwayHelp('5')).toBe('Away means this Mac went unused for 5 minutes.');
    expect(logic.phoneAwayHelp('1')).toBe('Away means this Mac went unused for 1 minute.');
});

test('the phone is offered for events only once a service is chosen', () => {
    expect(logic.notifyDevices('').map((device) => device.label)).toEqual(['Mac']);
    expect(logic.notifyDevices('ntfy').map((device) => device.label)).toEqual(['Mac', 'Phone']);
});

test('an event is switched for one device, and leaves the others as they are', () => {
    const all = { finished: true, needs_permission: true, plan_ready: true, stopped: true };
    const before = { banners: true, mac_events: all, phone_events: all };
    const after = logic.withEvent(before, 'phone_events', 'plan_ready', false);
    expect(after).toStrictEqual({ ...before, phone_events: { ...all, plan_ready: false } });
    expect(before.phone_events.plan_ready, 'the ones before stay, to go back to').toBe(true);
    expect(logic.withEvent(after, 'phone_events', 'plan_ready', true)).toStrictEqual(before);
    expect(logic.withEvent(before, 'watch_events', 'plan_ready', false)).toBe(before);
    expect(logic.withEvent(before, 'mac_events', 'lunch', false)).toBe(before);
});

test('quiet hours start and end at any half hour, and say when they end the next day', () => {
    expect(logic.quietTimes).toHaveLength(48);
    expect(logic.quietTimes.slice(0, 3).map((time) => time.value)).toEqual(['00:00', '00:30', '01:00']);
    expect(logic.quietTimes.at(-1)?.value).toBe('23:30');
    expect(logic.quietTimesHelp('22:00', '08:00')).toBe('Ends the next day.');
    expect(logic.quietTimesHelp('22:00', '00:00')).toBe('Ends the next day.');
    expect(logic.quietTimesHelp('09:00', '12:30')).toBe('');
    expect(logic.quietTimesHelp('08:00', '08:00')).toBe('All day long.');
});

test('an outgoing server’s port may be a mail port below 1024, and left empty is the usual one', () => {
    expect(logic.parseRelayPort('25', 'none')).toBe(25);
    expect(logic.parseRelayPort(' 2525 ', 'starttls')).toBe(2525);
    expect(logic.parseRelayPort('', 'tls')).toBe(465);
    expect(logic.parseRelayPort('', 'starttls')).toBe(587);
    for (const bad of ['0', '65536', 'abc', '5.5', '-1']) expect(logic.parseRelayPort(bad, 'tls'), bad).toBe(null);
});

test('the coding agents row says what it does, where Vixen was added, and why it left a file alone', () => {
    const client = (name: string, state: ClientStatus['state'], problem: string | null = null): ClientStatus => ({ client: name, file: `~/.${name}`, state, problem });
    const all = [client('Claude Code', 'added'), client('Codex', 'not_installed'), client('Cursor', 'added')];
    expect(logic.codingAgentsHelp(false, all)).toBe('Claude Code, Codex and Cursor get Vixen’s mail, services and browser.');
    expect(logic.codingAgentsHelp(true, all)).toBe('Added to Claude Code and Cursor.');
    expect(logic.codingAgentsHelp(true, [client('Claude Code', 'added'), client('Codex', 'added'), client('Cursor', 'added')])).toBe('Added to Claude Code, Codex and Cursor.');
    expect(logic.codingAgentsHelp(true, [client('Codex', 'added')])).toBe('Added to Codex.');
    expect(logic.codingAgentsHelp(true, [client('Codex', 'not_installed')])).toBe('None of Claude Code, Codex or Cursor is installed.');
    const broken = 'Vixen left ~/.cursor/mcp.json alone because it isn’t valid JSON. Fix it, then switch this off and on again.';
    expect(logic.codingAgentsHelp(true, [...all, client('Cursor', 'refused', broken)])).toBe(broken);
    expect(logic.codingAgentsHelp(false, [client('Cursor', 'refused', broken)]), 'even off, a file it couldn’t clean up').toBe(broken);
});

test('coding tools show their version and status, and only installed ones are listed', () => {
    const tools = [
        codingTool({ name: 'Claude Code', program: 'claude', version: '2.1.3', status: 'Up to date.' }),
        codingTool({ name: 'Codex', program: 'codex', standing: 'missing', version: null, status: 'Not installed.' }),
        codingTool({ name: 'Gemini', program: 'gemini', standing: 'failed', version: '0.11.0', status: 'The update failed, so 0.11.0 stays.' }),
    ];
    expect(logic.codingToolRows(tools, true)).toEqual([
        { program: 'claude', label: 'Claude Code 2.1.3', help: 'Up to date.', failed: false, button: { label: 'Update Now', disabled: false } },
        { program: 'gemini', label: 'Gemini 0.11.0', help: 'The update failed, so 0.11.0 stays.', failed: true, button: { label: 'Update Now', disabled: false } },
    ]);
});

test('a coding tool being checked can’t be asked again, and one Vixen can’t update has no button', () => {
    const [busy, manual, unread] = logic.codingToolRows(
        [codingTool({ standing: 'busy' }), codingTool({ standing: 'manual', status: 'Installed in a way Vixen can’t update.' }), codingTool({ version: null })],
        true,
    );
    expect(busy?.button).toEqual({ label: 'Checking…', disabled: true });
    expect(manual?.button).toBeNull();
    expect(unread?.label).toBe('Codex');
});

test('with coding tool updates switched off, no tool offers Update Now', () => {
    expect(logic.codingToolRows([codingTool(), codingTool({ standing: 'failed' })], false).map((row) => row.button)).toEqual([null, null]);
});

test('every writing style explains itself, the repository’s first', () => {
    expect(logic.writingStyles.map((style) => style.value)).toEqual(['repository', 'conventional', 'own']);
    const helps = logic.writingStyles.map((style) => logic.writingStyleHelp(style.value));
    expect(new Set(helps).size, 'each its own').toBe(3);
});

test('a picked way to merge says it isn’t swapped, and a project can also follow Settings', () => {
    expect(logic.mergeMethodHelp('automatic')).toContain('what GitHub allows');
    for (const method of ['merge', 'squash', 'rebase']) expect(logic.mergeMethodHelp(method), method).toContain('Vixen stops');
    expect(logic.projectMergeMethods.map((choice) => choice.value)).toEqual(['', ...logic.mergeMethods.map((method) => method.value)]);
});

test('the example branch shows the prefix, or none', () => {
    expect(logic.exampleBranch('ann/')).toBe('ann/fix-login');
    expect(logic.exampleBranch('')).toBe('fix-login');
});

test('a failed save takes back only what it changed, and not what was changed since', () => {
    const before = { sounds: true, effort: 'high', limit: '5' };
    const tried = { ...before, sounds: false };
    expect(logic.withoutChange(tried, before, tried)).toEqual(before);
    expect(logic.withoutChange({ ...tried, effort: 'low' }, before, tried), 'another setting stays').toEqual({ ...before, effort: 'low' });
    const again = { ...before, limit: '10' };
    expect(logic.withoutChange({ ...again, limit: '20' }, before, again), 'the same one, changed again').toEqual({ ...before, limit: '20' });
});
