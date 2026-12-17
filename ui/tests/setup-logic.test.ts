import { expect, test } from 'vitest';
import type { SetupView } from '../rust/SetupView.ts';
import { Setup } from '../setup-logic.ts';
import { kind, provider } from './fixtures.ts';

const kinds = [
    kind({ id: 'claude_code', name: 'Claude Code', auth: 'none', api: 'claude_code', builtin: true }),
    kind({ id: 'openai', name: 'OpenAI', auth: 'bearer', api: 'open_ai' }),
    kind({ id: 'anthropic', name: 'Anthropic', auth: 'anthropic', api: 'anthropic' }),
    kind({ id: 'ollama', name: 'Ollama', auth: 'optional_bearer', api: 'open_ai' }),
];
const claudeCode = provider({ id: 'claude_code', kind: 'claude_code', name: 'Claude Code', key_hint: '' });

function view(fields: Partial<SetupView> = {}): SetupView {
    return {
        claude: { installed: true, path: '/Users/someone/.local/bin/claude', version: '2.1.351', signed_in: true, plan: 'Claude Team plan' },
        keys: [],
        tools: [
            { id: 'git', found: true, detail: '2.39.5' },
            { id: 'brew', found: true, detail: '7.0.2' },
            { id: 'gh', found: true, detail: '2.80.0' },
        ],
        browser: { version: '140.0', downloading: null, error: null },
        mail: { port: 2525, running: true, error: null },
        ...fields,
    };
}

test('a signed-in Claude Code is ready and names its plan and version', () => {
    const [row] = Setup.agentRows(view(), [claudeCode], kinds);
    expect(row).toMatchObject({ name: 'Claude Code', tone: 'ready', status: 'Ready', detail: 'Claude Team plan · 2.1.351', action: null });
    expect(Setup.headline(Setup.readyCount(view(), [claudeCode], kinds))).toEqual(['You’re set.', '1 agent ready.']);
});

test('Claude Code that is missing or signed out offers to install or sign in', () => {
    const signedOut = view({ claude: { installed: true, path: '/c', version: '2.1.351', signed_in: false, plan: '' } });
    expect(Setup.claudeRow(signedOut.claude)).toMatchObject({ tone: 'missing', status: 'Not signed in', action: { id: 'sign-in', label: 'Sign in' } });
    const missing = view({ claude: { installed: false, path: '', version: '', signed_in: false, plan: '' } });
    expect(Setup.claudeRow(missing.claude)).toMatchObject({ status: 'Not installed', action: { label: 'Install' } });
    expect(Setup.headline(Setup.readyCount(missing, [claudeCode], kinds))[0]).toBe('Almost there.');
});

test('providers count as agents once they have what they need, and keys in the shell offer the rest', () => {
    const providers = [
        claudeCode,
        provider({ id: 'p1', kind: 'openai', name: 'OpenAI', key_hint: 'wxyz' }),
        provider({ id: 'p2', kind: 'anthropic', name: 'Anthropic', key_hint: '' }),
        provider({ id: 'p3', kind: 'ollama', name: 'Ollama', key_hint: '' }),
        provider({ id: 'p4', kind: 'openai', name: 'OpenAI 2', enabled: false }),
    ];
    const found = view({
        keys: [
            { kind: 'openai', variable: 'OPENAI_API_KEY' },
            { kind: 'google', variable: 'GEMINI_API_KEY' },
        ],
    });
    const rows = Setup.agentRows(found, providers, kinds);
    expect(rows.map((row) => [row.name, row.status, row.action?.label ?? null])).toEqual([
        ['Claude Code', 'Ready', null],
        ['OpenAI', 'Ready', null],
        ['Ollama', 'Ready', null],
        ['google', 'Key found in GEMINI_API_KEY', 'Set up'],
    ]);
    expect(rows[1]?.detail).toBe('API key …wxyz');
    expect(Setup.headline(Setup.readyCount(found, providers, kinds))).toEqual(['You’re set.', '3 agents ready.']);
});

test('tools that are missing say what they are for and how to get them', () => {
    const bare = view({
        tools: [
            { id: 'git', found: false, detail: '' },
            { id: 'brew', found: false, detail: '' },
            { id: 'gh', found: true, detail: '2.80.0, not signed in' },
        ],
        browser: { version: null, downloading: null, error: null },
        mail: { port: 2525, running: false, error: 'Port 2525 is already in use.' },
    });
    const rows = Setup.toolRows(bare);
    expect(rows.map((row) => [row.name, row.tone, row.action?.id ?? null])).toEqual([
        ['git', 'missing', 'install-git'],
        ['Homebrew', 'optional', 'get-brew'],
        ['GitHub CLI', 'optional', null],
        ['Browser', 'optional', 'get-browser'],
        ['Mail catcher', 'missing', 'mail-settings'],
    ]);
    expect(rows[2]?.status).toContain('gh auth login');
    expect(rows[4]?.status).toBe('Port 2525 is already in use.');

    const downloading = Setup.toolRows(view({ browser: { version: null, downloading: 42, error: null } }));
    expect(downloading.find((row) => row.id === 'browser')).toMatchObject({ status: 'Downloading… 42%', action: null });
    expect(Setup.toolRows(view()).every((row) => row.tone === 'ready')).toBe(true);
});

test('a found project shows where it is pushed, or its folder from home', () => {
    expect(Setup.projectWhere({ path: '/Users/someone/code/shop', remote: 'github.com/acme/shop' })).toBe('github.com/acme/shop');
    expect(Setup.projectWhere({ path: '/Users/someone/code/shop', remote: '' })).toBe('~/code/shop');
    expect(Setup.shortPath('/Users/someone')).toBe('~');
    expect(Setup.shortPath('/opt/work')).toBe('/opt/work');
});

test('the line under the heading counts agents, projects and the tools that are ready', () => {
    expect(Setup.summary(3, 2, Setup.toolRows(view()))).toBe('3 agents · 2 projects · all tools ready');
    const noBrowser = Setup.toolRows(view({ browser: { version: null, downloading: null, error: null } }));
    expect(Setup.summary(1, 0, noBrowser)).toBe('1 agent · 0 projects · 4 of 5 tools ready');
});
