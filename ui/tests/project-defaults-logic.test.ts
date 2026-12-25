import { expect, test } from 'vitest';
import * as ProjectDefaults from '../project-defaults-logic.ts';

const claude = {
    provider: 'claude_code',
    kind: 'claude_code',
    label: 'Claude Code',
    builtin: true,
    options: [
        { value: 'claude_code|', label: 'Default', model: '' },
        { value: 'claude_code|opus', label: 'Opus', model: 'opus' },
    ],
};
const settings = { model: 'claude_code|', effort: 'high', permission: 'auto', budget: '20' };
const nothing = { model: null, effort: null, permission_mode: null, agent_budget: null, instructions: '', branch_prefix: null };

test('a project that picks nothing starts its agents as Settings says', () => {
    expect(ProjectDefaults.defaultsIn(settings, nothing, [claude])).toEqual(settings);
    expect(ProjectDefaults.defaultsIn(settings, undefined, [claude])).toEqual(settings);
});

test('a project’s picks go before Settings, also when they are empty', () => {
    const own = { ...nothing, model: { provider: 'claude_code', model: 'opus' }, effort: '', permission_mode: 'plan', agent_budget: '' };
    expect(ProjectDefaults.defaultsIn(settings, own, [claude])).toEqual({ model: 'claude_code|opus', effort: '', permission: 'plan', budget: '' });
});

test('a pick whose provider is gone runs on the Settings default, as Rust does', () => {
    const own = { ...nothing, model: { provider: 'openrouter', model: 'gpt-5' } };
    expect(ProjectDefaults.defaultsIn(settings, own, [claude]).model).toBe('claude_code|');
});

test('a menu tells following Settings apart from picking nothing', () => {
    expect(ProjectDefaults.menuValue(null)).toBe(ProjectDefaults.FOLLOW);
    expect(ProjectDefaults.menuValue('')).toBe('');
    expect(ProjectDefaults.pickOf(ProjectDefaults.FOLLOW)).toBeNull();
    expect(ProjectDefaults.pickOf('')).toBe('');
    expect(ProjectDefaults.modelPickOf(ProjectDefaults.FOLLOW)).toBeNull();
    expect(ProjectDefaults.modelPickOf('claude_code|opus')).toEqual({ provider: 'claude_code', model: 'opus' });
    for (const options of [ProjectDefaults.effortOptions, ProjectDefaults.permissionOptions, ProjectDefaults.budgetOptions]) {
        expect(options[0]).toEqual({ value: ProjectDefaults.FOLLOW, label: 'As in Settings' });
        expect(new Set(options.map((option) => option.value)).size).toBe(options.length);
    }
});

test('a saved model that isn’t offered now stays in the menu, so saving keeps it', () => {
    const labels = (saved: Parameters<typeof ProjectDefaults.modelOptions>[1]) => ProjectDefaults.modelOptions([claude], saved).map((option) => option.label);
    expect(labels(null)).toEqual(['As in Settings', 'Claude Code default', 'Opus · Claude Code']);
    expect(labels({ provider: 'claude_code', model: 'opus' })).toEqual(['As in Settings', 'Claude Code default', 'Opus · Claude Code']);
    expect(labels({ provider: 'openrouter', model: 'gpt-5' })[1]).toBe('gpt-5 (unavailable)');
});
